package engine

import (
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"reflect"

	"cosmossdk.io/store/prefix"
	storetypes "cosmossdk.io/store/types"

	sdk "github.com/cosmos/cosmos-sdk/types"

	"github.com/CosmWasm/wasmd/x/wasm/keeper"
	"github.com/CosmWasm/wasmd/x/wasm/types"
	wasmvm "github.com/CosmWasm/wasmvm/v2"
	wasmvmtypes "github.com/CosmWasm/wasmvm/v2/types"
)

// call is what wasmd gives an engine for one message, and what this one takes out of it.
type call struct {
	engine *Engine
	query  keeper.QueryHandler
	api    wasmvm.GoAPI
	meter  storetypes.GasMeter
	prefix []byte
	// store is the contract's, without a gas meter
	store prefix.Store
	// lost is the SDK gas of the last query if it ran out of gas. wasmvm doesn't learn of that gas, but the meter has it.
	lost  storetypes.Gas
	spent bool
}

// open finds the store and the gas meter behind what wasmd passes. wasmvm's interfaces have neither: its store charges for each access,
// and its gas meter can only be read. But the launcher reads ahead, reads twice, and charges by itself, so both would be wrong here.
func (e *Engine) open(contract string, api wasmvm.GoAPI, querier wasmvm.Querier) (*call, error) {
	c := &call{engine: e, api: api}
	switch q := querier.(type) {
	case keeper.QueryHandler:
		c.query = q
	case *keeper.QueryHandler:
		c.query = *q
	default:
		return nil, fmt.Errorf("the querier has to be wasmd's QueryHandler, not %T", querier)
	}
	if c.query.Caller.String() != contract {
		return nil, fmt.Errorf("the querier is that of %s, and the message for %s", c.query.Caller, contract)
	}
	ctx := c.query.Ctx
	c.meter = ctx.GasMeter()
	// The launcher has its own copy of these prices.
	if g := ctx.KVGasConfig(); g != e.config.GasConfig {
		return nil, fmt.Errorf("the chain's prices for the storage are %+v, and the engine is set to %+v", g, e.config.GasConfig)
	}
	if used := c.meter.GasConsumed(); used <= math.MaxUint64/e.config.GasMultiplier && c.query.GasConsumed() != used*e.config.GasMultiplier {
		return nil, fmt.Errorf("one SDK gas isn't %d CosmWasm gas on this chain", e.config.GasMultiplier)
	}
	c.prefix = types.GetContractStorePrefix(c.query.Caller)
	c.store = e.storeOf(ctx, c.prefix)
	return c, nil
}

func (e *Engine) storeOf(ctx sdk.Context, of []byte) prefix.Store {
	return prefix.NewStore(ctx.MultiStore().GetKVStore(e.config.StoreKey()), of)
}

// outcome is what the launcher says of a message.
type outcome struct {
	ok      bool
	reply   []byte
	changes []change
	kind    byte
	text    []byte
	gas     gasReport
	logs    [][]byte
}

const (
	outOfGas = iota
	aborted
	trapped
	refused
	stackFull
	noSuchEntry
	chainSaidNo
)

func laneOf(entry byte, ctx sdk.Context) byte {
	if ctx.ExecMode() == sdk.ExecModeSimulate ||
		ctx.ExecMode() == sdk.ExecModeReCheck ||
		ctx.IsCheckTx() ||
		ctx.IsReCheckTx() {
		return laneQuery
	}
	if entry == entryQuery && ctx.ExecMode() != sdk.ExecModeFinalize {
		return laneQuery
	}
	return laneConsensus
}

func (e *Engine) run(entry byte, checksum wasmvm.Checksum, env wasmvmtypes.Env, args [][]byte, api wasmvm.GoAPI, querier wasmvm.Querier,
	gasLimit uint64, deserCost wasmvmtypes.UFraction, response any,
) (uint64, error) {
	if err := checkChecksum(checksum); err != nil {
		return 0, err
	}
	envBin, err := json.Marshal(env)
	if err != nil {
		return 0, err
	}
	c, err := e.open(env.Contract.Address, api, querier)
	if err != nil {
		e.fail(err, true)
	}
	o := newFrame(tagRun)
	o.b = append(o.b, checksum...)
	o.u8(entry)
	o.u32(uint32(1 + len(args)))
	o.bytes(envBin)
	for _, a := range args {
		o.bytes(a)
	}
	o.u64(gasLimit)
	o.u32(uint32(len(c.prefix)))
	o.u8(laneOf(entry, c.query.Ctx))

	var got outcome
	err = e.again(func(fresh bool) error {
		var err error
		got, err = c.attempt(o, fresh)
		if errors.Is(err, errUnknownCode) {
			if err := e.restore(checksum); err != nil {
				return err
			}
			got, err = c.attempt(o, fresh)
		}
		return err
	})
	if err != nil {
		e.fail(err, committing(c.query.Ctx))
	}
	return c.settle(&got, gasLimit, deserCost, response)
}

// attempt sends the message once, and answers the launcher's questions. It changes nothing in the chain's state.
func (c *call) attempt(message *out, fresh bool) (got outcome, err error) {
	c.lost, c.spent = 0, false
	k, err := c.engine.connect(fresh)
	if err != nil {
		return got, err
	}
	// Without an outcome the launcher may still wait for an answer. This is also so if a query panics with the fault of another contract.
	agreed := false
	defer func() {
		if agreed {
			c.engine.release(k)
		} else {
			k.close()
		}
	}()
	tag, i, err := k.ask(message)
	for {
		if err != nil {
			return got, err
		}
		var answer *out
		switch tag {
		case tagOk:
			got = outcome{ok: true, reply: i.bytes(), changes: i.changes(), gas: i.report(), logs: i.blobs()}
			agreed = i.done() == nil
			return got, i.err
		case tagFailed:
			got = outcome{kind: i.u8(), text: i.bytes(), gas: i.report(), logs: i.blobs()}
			agreed = i.done() == nil
			return got, i.err
		case tagFault:
			err := readFault(i)
			agreed = i.err == nil
			return got, err
		case tagGet:
			keys := i.blobs()
			answer = newFrame(tagValues)
			answer.u32(uint32(len(keys)))
			for _, key := range keys {
				value := c.store.Get(key)
				answer.opt(value, value != nil)
			}
		case tagRange:
			start, _ := i.opt()
			end, _ := i.opt()
			order, limit := i.u8(), i.u32()
			if i.err == nil {
				answer = c.entries(start, end, order, limit)
			}
		case tagQuery:
			request, gasLeft, soFar := i.bytes(), i.u64(), i.changes()
			if i.err == nil {
				answer = c.ask(request, gasLeft, soFar)
			}
		case tagAddress:
			op, input := i.u8(), i.bytes()
			if i.err == nil {
				answer = c.address(op, input)
			}
		}
		if i.done() != nil || answer == nil {
			return got, errFrame
		}
		tag, i, err = k.ask(answer)
	}
}

func (c *call) entries(start, end []byte, order byte, limit uint32) *out {
	var it storetypes.Iterator
	switch order {
	case 1:
		it = c.store.Iterator(start, end)
	case 2:
		it = c.store.ReverseIterator(start, end)
	default:
		return nil
	}
	defer it.Close()
	o := newFrame(tagEntries)
	o.u32(0)
	n := uint32(0)
	for ; n < limit && it.Valid(); it.Next() {
		o.bytes(it.Key())
		o.bytes(it.Value())
		n++
	}
	for i := range 4 {
		o.b[5+i] = byte(n >> (8 * i))
	}
	return o
}

const (
	said  = 0 // an answer for the contract
	wrong = 1 // for an address: what is wrong with it, for the contract
)

func answered(tag, kind byte, b []byte, internal, external uint64) *out {
	o := newFrame(tag)
	o.u8(kind)
	o.bytes(b)
	o.u64(internal)
	o.u64(external)
	return o
}

// ranOutText is what the launcher hears, and repeats, if the chain runs out of gas in its own code.
const ranOutText = "out of gas in the chain"

// panicked says how a panic of the chain's code ends the contract, as wasmvm does (internal/api/callbacks.go, recoverPanic).
func panicked(rec any) (text string, ranOut bool) {
	if f, ok := rec.(*Fault); ok {
		// Another contract couldn't be run. Then this one can't either.
		panic(f)
	}
	if reflect.TypeOf(rec).Name() == "ErrorOutOfGas" {
		return ranOutText, true
	}
	return "panic in the chain's code", false
}

// ask has the chain answer a contract's query. The chain sees what the contract has written so far, and none of it stays.
func (c *call) ask(request []byte, gasLeft uint64, soFar []change) (answer *out) {
	ctx, _ := c.query.Ctx.CacheContext()
	// The query's gas is charged with all the rest, once.
	meter := storetypes.NewInfiniteGasMeter()
	q := c.query
	q.Ctx = ctx.WithGasMeter(meter)
	c.lost, c.spent = 0, false
	defer func() {
		if rec := recover(); rec != nil {
			text, ranOut := panicked(rec)
			if !ranOut {
				c.query.Ctx.Logger().Error("panic in a contract's query", "panic", rec)
			}
			c.lost, c.spent = meter.GasConsumed(), ranOut
			answer = answered(tagAnswer, 1, []byte(text), 0, 0)
		}
	}()
	store := c.engine.storeOf(q.Ctx, c.prefix)
	for _, ch := range soFar {
		if ch.removed {
			store.Delete(ch.key)
		} else {
			store.Set(ch.key, ch.value)
		}
	}
	result := wasmvmtypes.RustQuery(q, request, gasLeft)
	return answered(tagAnswer, said, rustJSON(result), 0, q.GasConsumed())
}

func (c *call) address(op byte, input []byte) (answer *out) {
	const fatal = 2
	defer func() {
		if rec := recover(); rec != nil {
			text, _ := panicked(rec)
			answer = answered(tagChecked, fatal, []byte(text), 0, 0)
		}
	}()
	var (
		result []byte
		cost   uint64
		err    error
	)
	switch op {
	case 0:
		cost, err = c.api.ValidateAddress(string(input))
	case 1:
		result, cost, err = c.api.CanonicalizeAddress(string(input))
	case 2:
		var human string
		human, cost, err = c.api.HumanizeAddress(input)
		result = []byte(human)
	default:
		return nil
	}
	if err != nil {
		return answered(tagChecked, wrong, userError(err), cost, 0)
	}
	if op != 0 && len(result) == 0 {
		panic("an address function gave nothing")
	}
	return answered(tagChecked, said, result, cost, 0)
}

// charge takes SDK gas from the meter. If that is too much, the meter shows it, and wasmd ends the transaction when it looks.
func (c *call) charge(gas storetypes.Gas) {
	defer func() {
		if rec := recover(); rec != nil && reflect.TypeOf(rec).Name() != "ErrorOutOfGas" {
			panic(rec)
		}
	}()
	c.meter.ConsumeGas(gas, "contract storage and queries")
}

// settle does to the chain's state and gas meter what the contract's run would have done through wasmvm.
func (c *call) settle(o *outcome, gasLimit uint64, deserCost wasmvmtypes.UFraction, response any) (uint64, error) {
	e, ctx := c.engine, c.query.Ctx
	if e.config.Debug {
		for _, l := range o.logs {
			ctx.Logger().Info("contract debug", "contract", c.query.Caller.String(), "message", string(l))
		}
	}
	external, used := o.gas.external, o.gas.internal
	var partial storetypes.Gas
	if !o.ok && o.kind == outOfGas {
		if last, ok := readLast(o.text); ok {
			if at, over := last.over(gasLimit); over {
				// The chain's meter itself ran out within this access, and wasmvm never learned of its price.
				external, used = last.external, gasLimit-last.external-last.left
				partial = at / e.config.GasMultiplier
			}
		}
	}
	if external%e.config.GasMultiplier != 0 {
		e.fail(fmt.Errorf("the launcher's prices don't fit to %d gas for one SDK gas", e.config.GasMultiplier), committing(ctx))
	}
	c.charge(external/e.config.GasMultiplier + partial)

	if !o.ok {
		if o.kind == chainSaidNo && c.spent && string(o.text) == ranOutText {
			c.charge(c.lost)
			return used, wasmvmtypes.OutOfGasError{}
		}
		return used, o.error()
	}
	for _, ch := range o.changes {
		if len(ch.key) == 0 && !ch.removed {
			// The SDK's stores panic at this key, and the launcher ends the run there.
			e.fail(errors.New("the launcher lets a contract write to the empty key, which the chain's store doesn't (no_empty_key)"), committing(ctx))
		}
	}
	for _, ch := range o.changes {
		if ch.removed {
			c.store.Delete(ch.key)
		} else {
			c.store.Set(ch.key, ch.value)
		}
	}
	report := wasmvmtypes.GasReport{Limit: o.gas.limit, Remaining: o.gas.remaining, UsedExternally: external, UsedInternally: used}
	err := deserialize(gasLimit, deserCost, &report, o.reply, response)
	return report.UsedInternally, err
}

func (o *outcome) error() error {
	switch o.kind {
	case outOfGas:
		return wasmvmtypes.OutOfGasError{}
	case aborted:
		return fmt.Errorf("the contract aborted: %s", o.text)
	case trapped:
		return errors.New("the contract trapped")
	case refused:
		return fmt.Errorf("a host function refused: %s", o.text)
	case stackFull:
		return errors.New("the contract's stack is full")
	case noSuchEntry:
		return errors.New("the contract doesn't have this entry point")
	}
	return fmt.Errorf("the chain refused: %s", o.text)
}
