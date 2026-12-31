//go:build cgo

package engine

import (
	"bufio"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"math/rand"
	"os"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
	"testing"

	"cosmossdk.io/store/prefix"
	storetypes "cosmossdk.io/store/types"
	"github.com/stretchr/testify/require"

	sdk "github.com/cosmos/cosmos-sdk/types"
	distributionkeeper "github.com/cosmos/cosmos-sdk/x/distribution/keeper"

	"github.com/CosmWasm/wasmd/x/wasm/keeper"
	"github.com/CosmWasm/wasmd/x/wasm/types"
	wasmvm "github.com/CosmWasm/wasmvm/v2"
	wasmvmtypes "github.com/CosmWasm/wasmvm/v2/types"
)

// These tests call the methods of the two engines directly, each time as wasmd's keeper does: the store behind a gas meter, wasmd's own
// querier, and wasmd's gas register.

const mult = types.DefaultGasMultiplier

// wasmd doesn't export its own (x/wasm/keeper/api.go).
var api = wasmvm.GoAPI{
	HumanizeAddress: func(canon []byte) (string, uint64, error) {
		if err := sdk.VerifyAddressFormat(canon); err != nil {
			return "", 5 * mult, err
		}
		return sdk.AccAddress(canon).String(), 5 * mult, nil
	},
	CanonicalizeAddress: func(human string) ([]byte, uint64, error) {
		bz, err := sdk.AccAddressFromBech32(human)
		return bz, 4 * mult, err
	},
	ValidateAddress: func(human string) (uint64, error) {
		canonicalized, err := sdk.AccAddressFromBech32(human)
		if err != nil {
			return 4 * mult, err
		}
		if canonicalized.String() != human {
			return 9 * mult, errors.New("address not normalized")
		}
		return 9 * mult, nil
	},
}

var deserCost = wasmvmtypes.UFraction{Numerator: mult, Denominator: 1}

// bench holds a chain's state and the two engines.
type bench struct {
	ctx     sdk.Context
	keepers keeper.TestKeepers
	vm      types.WasmEngine
	ours    *Engine
	// self is the contract that is called.
	self    sdk.AccAddress
	plugins keeper.WasmVMQueryHandler
}

func newBench(t testing.TB) *bench {
	b := &bench{vm: original(t)}
	b.ctx, b.keepers = keeper.CreateTestInput(t, false, keeper.BuiltInCapabilities(), keeper.WithWasmEngine(b.vm))
	b.ours = compiled(t, func() storetypes.StoreKey { return b.keepers.WasmStoreKey })
	b.self = make([]byte, 32)
	for i := range b.self {
		b.self[i] = byte(i * 7)
	}
	b.plugins = keeper.DefaultQueryPlugins(b.keepers.BankKeeper, b.keepers.StakingKeeper, distributionkeeper.NewQuerier(b.keepers.DistKeeper), b.keepers.IBCKeeper.ChannelKeeper, b.keepers.WasmKeeper)
	return b
}

// store puts code into both engines, and says whether both took it.
func (b *bench) store(t testing.TB, wasm []byte) (wasmvm.Checksum, bool) {
	sum, err := b.vm.StoreCodeUnchecked(wasm)
	if err != nil {
		return nil, false
	}
	ours, err := b.ours.StoreCodeUnchecked(wasm)
	if err != nil {
		// Code of old chains. libwasmvm keeps it but can't run it, so no message to it succeeds there either.
		m := execute(sum, wasmvmtypes.MessageInfo{Sender: b.self.String()}, []byte(`{}`))
		old := b.call(b.vm, m, entries{}, 1<<30)
		require.Error(t, old.err)
		report, reportErr := b.vm.AnalyzeCode(sum)
		t.Logf("only libwasmvm keeps this code: %.200v\n  there execute uses %d gas and gives %.200v\n  and its analysis is %+v %v", err, old.used, old.err, report, reportErr)
		return nil, false
	}
	require.Equal(t, sum, ours)
	return sum, true
}

// invocation calls a method of an engine, whichever it is.
type invocation func(e types.WasmEngine, env wasmvmtypes.Env, store wasmvm.KVStore, q wasmvm.Querier, meter wasmvm.GasMeter, limit uint64) (any, uint64, error)

type message struct {
	name string
	run  invocation
	// ibc: the gas meter isn't multiplied, as in wasmd's relay.go
	ibc bool
}

// end is all that a call leaves behind.
type end struct {
	response string
	err      error
	used     uint64
	// consumed is the chain's meter in SDK gas, after wasmd has charged what the engine says
	consumed uint64
	storage  entries
}

func gasLimit(m storetypes.GasMeter) uint64 {
	if m.Limit() == math.MaxUint64 {
		return math.MaxUint64
	}
	return (m.Limit() - m.GasConsumedToLimit()) * mult
}

// call runs a message on a copy of the state, with so much SDK gas.
func (b *bench) call(e types.WasmEngine, m message, before entries, gas uint64) (out end) {
	ctx, _ := b.ctx.CacheContext()
	pre := types.GetContractStorePrefix(b.self)
	raw := prefix.NewStore(ctx.MultiStore().GetKVStore(b.keepers.WasmStoreKey), pre)
	for k, v := range before {
		raw.Set([]byte(k), v)
	}
	var meter storetypes.GasMeter = storetypes.NewInfiniteGasMeter()
	if gas != math.MaxUint64 {
		meter = storetypes.NewGasMeter(gas)
	}
	ctx = ctx.WithGasMeter(meter)
	reg := types.NewDefaultWasmGasRegister()
	store := types.NewStoreAdapter(prefix.NewStore(ctx.KVStore(b.keepers.WasmStoreKey), pre))
	q := keeper.NewQueryHandler(ctx, b.plugins, b.self, reg)
	var gm wasmvm.GasMeter = keeper.NewMultipliedGasMeter(meter, reg)
	if m.ibc {
		gm = meter
	}
	response, used, err := m.run(e, types.NewEnv(ctx, b.self), store, q, gm, gasLimit(meter))
	func() {
		defer func() { _ = recover() }()
		meter.ConsumeGas(reg.FromWasmVMGas(used), "wasm contract")
	}()
	if v := reflect.ValueOf(response); response != nil && !v.IsNil() {
		text, _ := json.Marshal(response)
		out.response = string(text)
	}
	out.err, out.used, out.consumed, out.storage = err, used, meter.GasConsumed(), dump(raw)
	return out
}

// kind is what an error is, apart from the words, which are only for people.
func kind(err error) string {
	switch {
	case err == nil:
		return "ok"
	case errors.As(err, new(*json.SyntaxError)):
		return "reply isn't JSON"
	case errors.As(err, &wasmvmtypes.OutOfGasError{}):
		return "out of gas"
	case strings.Contains(err.Error(), "Ran out of gas during contract execution"):
		// The gas ran out in a host function. wasmvm has no type for that, and wasmd asks for the type nowhere (v0.60.11).
		return "out of gas"
	case strings.Contains(err.Error(), "nsufficient gas left to deserialize"):
		return err.Error()
	case strings.Contains(err.Error(), "Panic in FFI call"), strings.Contains(err.Error(), "the chain refused: "):
		return "panic in the chain"
	case strings.Contains(err.Error(), "borted: "):
		return "aborted"
	}
	return "failed"
}

// differs says what isn't the same. After a failure wasmvm leaves what the contract wrote until then, and wasmd's callers drop it. The
// compiled engine leaves nothing, so the storage is compared only if the contract itself came to its end.
func differs(want, got end) string {
	var out []string
	if kind(want.err) != kind(got.err) {
		out = append(out, fmt.Sprintf("end: %v, and here %v", want.err, got.err))
	}
	if want.response != got.response {
		out = append(out, fmt.Sprintf("response: %s, and here %s", want.response, got.response))
	}
	if want.used != got.used {
		out = append(out, fmt.Sprintf("gas used: %d, and here %d", want.used, got.used))
	}
	if want.consumed != got.consumed {
		out = append(out, fmt.Sprintf("SDK gas: %d, and here %d", want.consumed, got.consumed))
	}
	ended := want.err == nil || strings.Contains(kind(want.err), "deserialize") || kind(want.err) == "reply isn't JSON"
	if ended && !want.storage.equal(got.storage) {
		out = append(out, "storage")
	}
	return strings.Join(out, "; ")
}

type tally struct {
	kinds map[string]int
	wrong []string
}

func (c *tally) add(name string, want, got end) {
	if c.kinds == nil {
		c.kinds = map[string]int{}
	}
	k := kind(want.err)
	if len(k) > 20 {
		k = "too little gas to read the reply"
	}
	c.kinds[k]++
	if d := differs(want, got); d != "" {
		c.wrong = append(c.wrong, name+": "+d)
	}
}

func (c *tally) count() (n int) {
	for _, k := range c.kinds {
		n += k
	}
	return n
}

func (c *tally) report(t *testing.T, what string) {
	n := c.count()
	t.Logf("%s: %d calls in both engines %v, %d different", what, n, c.kinds, len(c.wrong))
	for i, w := range c.wrong {
		if i == 15 {
			break
		}
		t.Errorf("%.700s", w)
	}
}

// both runs a message in both engines: with no limit, with just enough gas, one less, and some limits below.
func (b *bench) both(c *tally, name string, m message, before entries, r *rand.Rand, cuts int) end {
	want := b.call(b.vm, m, before, math.MaxUint64)
	c.add(name, want, b.call(b.ours, m, before, math.MaxUint64))
	limits := []uint64{want.consumed + 1, want.consumed, want.consumed - 1}
	for range cuts {
		limits = append(limits, uint64(r.Int63n(int64(want.consumed)+1)))
	}
	if cuts > 0 {
		for _, l := range limits {
			c.add(fmt.Sprintf("%s with %d SDK gas", name, l), b.call(b.vm, m, before, l), b.call(b.ours, m, before, l))
		}
	}
	return want
}

func execute(sum wasmvm.Checksum, info wasmvmtypes.MessageInfo, msg []byte) message {
	return message{name: "execute", run: func(e types.WasmEngine, env wasmvmtypes.Env, s wasmvm.KVStore, q wasmvm.Querier, g wasmvm.GasMeter, l uint64) (any, uint64, error) {
		return e.Execute(sum, env, info, msg, s, api, q, g, l, deserCost)
	}}
}

func instantiate(sum wasmvm.Checksum, info wasmvmtypes.MessageInfo, msg []byte) message {
	return message{name: "instantiate", run: func(e types.WasmEngine, env wasmvmtypes.Env, s wasmvm.KVStore, q wasmvm.Querier, g wasmvm.GasMeter, l uint64) (any, uint64, error) {
		return e.Instantiate(sum, env, info, msg, s, api, q, g, l, deserCost)
	}}
}

func query(sum wasmvm.Checksum, msg []byte) message {
	return message{name: "query", run: func(e types.WasmEngine, env wasmvmtypes.Env, s wasmvm.KVStore, q wasmvm.Querier, g wasmvm.GasMeter, l uint64) (any, uint64, error) {
		return e.Query(sum, env, msg, s, api, q, g, l, deserCost)
	}}
}

func lines(t testing.TB, name string) [][]string {
	f, err := os.Open(filepath.Join(trial, "in", name))
	require.NoError(t, err)
	defer f.Close()
	var all [][]string
	s := bufio.NewScanner(f)
	s.Buffer(nil, 1<<26)
	for s.Scan() {
		all = append(all, strings.Split(s.Text(), " "))
	}
	require.NoError(t, s.Err())
	return all
}

// The 113 messages to 27 contracts that trial/harness recorded, run anew on wasmd's own storage and prices
func TestRecordedMessages(t *testing.T) {
	b := newBench(t)
	all := contracts(t)
	sums := map[string]wasmvm.Checksum{}
	state := map[string]entries{}
	r := rand.New(rand.NewSource(1))
	var c tally
	replies := 0
	for _, f := range lines(t, "seq.txt") {
		name := f[0]
		if sums[name] == nil {
			sum, ok := b.store(t, all[name])
			require.True(t, ok, name)
			sums[name], state[name] = sum, entries{}
		}
		var args [][]byte
		for _, a := range strings.Split(f[3], ",") {
			args = append(args, here(unhex(t, a)))
		}
		var info wasmvmtypes.MessageInfo
		if len(args) == 3 {
			require.NoError(t, json.Unmarshal(args[1], &info))
		}
		var m message
		switch msg := args[len(args)-1]; f[2] {
		case "instantiate":
			m = instantiate(sums[name], info, msg)
		case "execute":
			m = execute(sums[name], info, msg)
		case "query":
			m = query(sums[name], msg)
		default:
			t.Fatal(f[2])
		}
		e := b.both(&c, strings.Join(f[:3], " "), m, state[name], r, 6)
		if e.err == nil {
			state[name] = e.storage
			if !strings.HasPrefix(e.response, `{"error"`) {
				replies++
			}
		}
	}
	t.Logf("%d messages had a reply that isn't an error", replies)
	c.report(t, "recorded messages")
}

// 3,000 random programs of reads, writes, removals and iterators
func TestStoragePrograms(t *testing.T) {
	b := newBench(t)
	wasm, err := os.ReadFile(filepath.Join(trial, "in", "drive", "contracts", "driver.wasm"))
	require.NoError(t, err)
	sum, ok := b.store(t, wasm)
	if !ok {
		t.Fatal("cosmwasm-vm doesn't take the driver")
	}
	r := rand.New(rand.NewSource(2))
	var c tally
	without := 0
	for i, f := range lines(t, filepath.Join("drive", "seq.txt")) {
		before := entries{}
		if f[4] != "-" {
			for _, e := range strings.Split(f[4], ",") {
				k, v, _ := strings.Cut(e, ":")
				before[string(unhex(t, k))] = unhex(t, v)
			}
		}
		if _, ok := before[""]; ok {
			// The SDK has no empty key. The recording is of a store that has.
			delete(before, "")
			without++
		}
		args := strings.Split(f[3], ",")
		cuts := 0
		if i%10 == 0 {
			cuts = 5
		}
		m := execute(sum, wasmvmtypes.MessageInfo{Sender: b.self.String()}, unhex(t, args[2]))
		b.both(&c, "program "+f[1], m, before, r, cuts)
	}
	t.Logf("%d programs would start with a value at the empty key, and start without it", without)
	c.report(t, "storage programs")
}

func sortedNames(all map[string][]byte) []string {
	names := make([]string, 0, len(all))
	for n := range all {
		names = append(names, n)
	}
	slices.Sort(names)
	return names
}
