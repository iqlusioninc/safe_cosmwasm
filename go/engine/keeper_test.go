//go:build cgo

package engine

import (
	"encoding/json"
	"errors"
	"fmt"
	"math/rand"
	"strings"
	"testing"

	sdkmath "cosmossdk.io/math"
	storetypes "cosmossdk.io/store/types"
	"github.com/stretchr/testify/require"

	sdk "github.com/cosmos/cosmos-sdk/types"

	"github.com/CosmWasm/wasmd/x/wasm/keeper"
	"github.com/CosmWasm/wasmd/x/wasm/types"
	wasmvm "github.com/CosmWasm/wasmvm/v2"
	wasmvmtypes "github.com/CosmWasm/wasmvm/v2/types"
)

// These tests run wasmd's keeper twice, once with each engine, and compare all that a transaction leaves: data, events, gas, and the wasm
// and bank stores.

type side struct {
	name string
	ctx  sdk.Context
	k    keeper.TestKeepers
	// first are the balances that wasmd's test setup makes, with random addresses.
	first entries
}

func (s *side) balances(ctx sdk.Context) entries {
	all := entries{}
	s.k.BankKeeper.IterateAllBalances(ctx.WithGasMeter(storetypes.NewInfiniteGasMeter()), func(a sdk.AccAddress, c sdk.Coin) bool {
		if key := string(a) + c.Denom; s.first[key] == nil {
			all[key] = []byte(c.Amount.String())
		}
		return false
	})
	return all
}

type pair struct {
	t     *testing.T
	sides [2]*side
	alice sdk.AccAddress
	bob   sdk.AccAddress
	steps map[string]int
	wrong int
}

// strange answers custom queries, so that contracts see all kinds of errors.
func strange(_ sdk.Context, request json.RawMessage) ([]byte, error) {
	var r struct {
		Ping        *struct{} `json:"ping"`
		Capitalized *struct {
			Text string `json:"text"`
		} `json:"capitalized"`
	}
	if err := json.Unmarshal(request, &r); err != nil {
		return nil, err
	}
	if r.Ping != nil {
		return []byte(`{"msg":"pong"}`), nil
	}
	if r.Capitalized == nil {
		return nil, wasmvmtypes.UnsupportedRequest{Kind: "custom"}
	}
	switch text := r.Capitalized.Text; text {
	case "odd text":
		return nil, types.MarkErrorDeterministic(errors.New("<a & b> \"q\" \\ \x01\x7f\b\f\n\r\t é \u2028 \xff\xfe end"))
	case "no text":
		return nil, types.MarkErrorDeterministic(errors.New(""))
	case "nothing":
		return nil, nil
	case "no kind":
		return nil, wasmvmtypes.UnsupportedRequest{}
	case "no code":
		return nil, wasmvmtypes.NoSuchCode{}
	case "no address":
		return nil, wasmvmtypes.NoSuchContract{}
	case "address":
		return nil, wasmvmtypes.NoSuchContract{Addr: "<x>"}
	case "invalid request":
		return nil, wasmvmtypes.InvalidRequest{Err: "bad \u2029", Request: []byte("abc")}
	case "invalid response":
		return nil, wasmvmtypes.InvalidResponse{Err: "bad", Response: []byte{0, 255}}
	case "unknown":
		return nil, wasmvmtypes.Unknown{}
	case "panic":
		panic("on purpose")
	case "gas":
		panic(storetypes.ErrorOutOfGas{Descriptor: "on purpose"})
	default:
		return json.Marshal(map[string]string{"text": strings.ToUpper(text)})
	}
}

func newPair(t *testing.T) *pair {
	vm := original(t)
	p := &pair{t: t, steps: map[string]int{}}
	p.alice, p.bob = make([]byte, 20), append(make([]byte, 19), 1)
	for i := range p.sides {
		s := &side{name: "libwasmvm"}
		var e types.WasmEngine = vm
		if i == 1 {
			s.name = "compiled"
			e = compiled(t, func() storetypes.StoreKey { return s.k.WasmStoreKey })
		}
		s.ctx, s.k = keeper.CreateTestInput(t, false, keeper.BuiltInCapabilities(), keeper.WithWasmEngine(e), keeper.WithQueryPlugins(&keeper.QueryPlugins{Custom: strange}))
		s.first = s.balances(s.ctx)
		s.k.Faucet.Fund(s.ctx, p.alice, sdk.NewCoin("stake", sdkmath.NewInt(1_000_000)))
		p.sides[i] = s
	}
	return p
}

type after struct {
	data, err, events string
	gas               uint64
	stores            [2]entries
}

func (s *side) do(gas uint64, commit bool, what func(ctx sdk.Context, k keeper.TestKeepers) (any, error)) (out after) {
	ctx, write := s.ctx.CacheContext()
	var meter storetypes.GasMeter = storetypes.NewInfiniteGasMeter()
	if gas != 0 {
		meter = storetypes.NewGasMeter(gas)
	}
	ctx = ctx.WithGasMeter(meter).WithEventManager(sdk.NewEventManager())
	func() {
		defer func() {
			if rec := recover(); rec != nil {
				if f, ok := rec.(*Fault); ok {
					panic(f)
				}
				out.err = fmt.Sprintf("panic %T", rec)
			}
		}()
		data, err := what(ctx, s.k)
		text, _ := json.Marshal(data)
		out.data = string(text)
		if err != nil {
			out.err = err.Error()
			// The engines' own words differ, and stay out of the state.
			if errors.Is(err, types.ErrVMError) {
				out.err = "VM error"
			}
		}
	}()
	events, _ := json.Marshal(ctx.EventManager().ABCIEvents())
	out.events, out.gas = string(events), meter.GasConsumed()
	if out.err == "" {
		out.stores = [2]entries{dump(ctx.MultiStore().GetKVStore(s.k.WasmStoreKey)), s.balances(ctx)}
		if commit {
			write()
		}
	}
	return out
}

func (p *pair) compare(name string, a, b after) bool {
	var d []string
	for _, x := range [][3]string{{"data", a.data, b.data}, {"error", a.err, b.err}, {"events", a.events, b.events}, {"gas", fmt.Sprint(a.gas), fmt.Sprint(b.gas)}} {
		if x[1] != x[2] {
			d = append(d, fmt.Sprintf("%s: %s, and here %s", x[0], x[1], x[2]))
		}
	}
	if !a.stores[0].equal(b.stores[0]) {
		d = append(d, "wasm store")
	}
	if !a.stores[1].equal(b.stores[1]) {
		d = append(d, "balances")
	}
	if len(d) > 0 {
		p.wrong++
		p.t.Errorf("%s: %.900s", name, strings.Join(d, "; "))
	}
	return len(d) == 0
}

// step does the same on both sides, first with several limits of gas, and then for good.
func (p *pair) step(name string, what func(ctx sdk.Context, k keeper.TestKeepers) (any, error)) after {
	p.t.Helper()
	r := rand.New(rand.NewSource(int64(len(p.steps))))
	full := p.sides[0].do(0, false, what)
	for _, gas := range []uint64{full.gas + 1, full.gas, full.gas - 1, 1 + uint64(r.Int63n(int64(full.gas))), 1 + uint64(r.Int63n(int64(full.gas))), 1 + uint64(r.Int63n(int64(full.gas))), 1 + uint64(r.Int63n(int64(full.gas)))} {
		a, b := p.sides[0].do(gas, false, what), p.sides[1].do(gas, false, what)
		p.compare(fmt.Sprintf("%s with %d gas", name, gas), a, b)
		if a.err == "" {
			p.steps["done"]++
		} else {
			p.steps["failed"]++
		}
	}
	a, b := p.sides[0].do(0, true, what), p.sides[1].do(0, true, what)
	p.compare(name, a, b)
	if a.err == "" {
		p.steps["done"]++
	} else {
		p.steps["failed"]++
	}
	return a
}

func (p *pair) upload(wasm []byte) uint64 {
	var id uint64
	out := p.step("store code", func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
		n, sum, err := k.ContractKeeper.Create(ctx, p.alice, wasm, nil)
		id = n
		return []any{n, sum}, err
	})
	require.Empty(p.t, out.err)
	return id
}

func (p *pair) create(id uint64, msg string, funds ...sdk.Coin) sdk.AccAddress {
	var made sdk.AccAddress
	out := p.step("instantiate "+msg, func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
		a, data, err := k.ContractKeeper.Instantiate(ctx, id, p.alice, p.alice, []byte(msg), "x", funds)
		made = a
		return []any{a.String(), data}, err
	})
	require.Empty(p.t, out.err, msg)
	return made
}

func (p *pair) execute(to sdk.AccAddress, msg string, funds ...sdk.Coin) after {
	return p.step("execute "+msg, func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
		return k.ContractKeeper.Execute(ctx, to, p.alice, []byte(msg), funds)
	})
}

func (p *pair) query(to sdk.AccAddress, msg string) after {
	return p.step("query "+msg, func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
		b, err := k.WasmKeeper.QuerySmart(ctx, to, []byte(msg))
		return string(b), err
	})
}

func (p *pair) done(what string) {
	p.t.Logf("%s: %v in both, %d different", what, p.steps, p.wrong)
}

func stake(n int64) sdk.Coin { return sdk.NewCoin("stake", sdkmath.NewInt(n)) }

func TestKeeperTokensAndEscrow(t *testing.T) {
	p := newPair(t)
	cw20 := p.create(p.upload(contract(t, "cw20_base-750acce3")), `{"name":"Token","symbol":"TOK","decimals":6,"initial_balances":[{"address":"`+p.alice.String()+`","amount":"1000"}]}`)
	require.Empty(t, p.execute(cw20, `{"transfer":{"recipient":"`+p.bob.String()+`","amount":"10"}}`).err)
	require.NotEmpty(t, p.execute(cw20, `{"transfer":{"recipient":"`+p.bob.String()+`","amount":"5000"}}`).err)
	require.Contains(t, p.query(cw20, `{"all_accounts":{}}`).data, p.bob.String())

	id := p.upload(contract(t, "hackatom-3f4cd47c"))
	init := `{"verifier":"` + p.alice.String() + `","beneficiary":"` + p.bob.String() + `"}`
	hack := p.create(id, init, stake(500))
	require.Empty(t, p.query(hack, `{"recurse":{"depth":2,"work":3}}`).err)
	require.Empty(t, p.query(hack, `{"other_balance":{"address":"`+p.alice.String()+`"}}`).err)
	require.NotEmpty(t, p.query(hack, `{"recurse":{"depth":12,"work":0}}`).err, "the query stack is limited")
	for _, msg := range []string{`{"cpu_loop":{}}`, `{"panic":{}}`, `{"user_errors_in_api_calls":{}}`, `{"allocate_large_memory":{"pages":600}}`} {
		if msg == `{"cpu_loop":{}}` {
			// It only ends for want of gas.
			what := func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
				return k.ContractKeeper.Execute(ctx, hack, p.alice, []byte(msg), nil)
			}
			require.True(t, p.compare(msg, p.sides[0].do(400_000, false, what), p.sides[1].do(400_000, false, what)))
			continue
		}
		p.execute(hack, msg)
	}
	p.step("sudo", func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
		return k.WasmKeeper.Sudo(ctx, hack, []byte(`{"steal_funds":{"recipient":"`+p.alice.String()+`","amount":[{"denom":"stake","amount":"7"}]}}`))
	})
	require.Empty(t, p.step("migrate", func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
		return k.ContractKeeper.Migrate(ctx, hack, p.alice, id, []byte(`{"verifier":"`+p.bob.String()+`"}`))
	}).err)
	require.NotEmpty(t, p.execute(hack, `{"release":{}}`).err, "the verifier has changed")
	require.Empty(t, p.step("migrate back", func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
		return k.ContractKeeper.Migrate(ctx, hack, p.alice, id, []byte(`{"verifier":"`+p.alice.String()+`"}`))
	}).err)
	require.Empty(t, p.execute(hack, `{"release":{}}`).err)
	for _, name := range []string{"hackatom_42-2feba100", "hackatom_420-def03d7d"} {
		id := p.upload(contract(t, name))
		p.step("migrate to "+name, func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
			return k.ContractKeeper.Migrate(ctx, hack, p.alice, id, []byte(`{"verifier":"`+p.alice.String()+`"}`))
		})
	}
	burner := p.upload(contract(t, "burner"))
	p.step("migrate to the burner", func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
		return k.ContractKeeper.Migrate(ctx, hack, p.alice, burner, []byte(`{"payout":"`+p.alice.String()+`","delete":100}`))
	})
	p.done("tokens and escrow")
}

func TestKeeperQueue(t *testing.T) {
	p := newPair(t)
	q := p.create(p.upload(contract(t, "queue")), `{}`)
	for i := range 6 {
		p.execute(q, fmt.Sprintf(`{"enqueue":{"value":%d}}`, i*3))
	}
	for _, msg := range []string{`{"count":{}}`, `{"sum":{}}`, `{"reducer":{}}`, `{"list":{}}`, `{"open_iterators":{"count":5}}`} {
		require.Empty(t, p.query(q, msg).err, msg)
	}
	p.execute(q, `{"dequeue":{}}`)
	// Pinned code costs less.
	require.Empty(t, p.step("pin", func(ctx sdk.Context, k keeper.TestKeepers) (any, error) { return nil, k.ContractKeeper.PinCode(ctx, 1) }).err)
	p.execute(q, `{"dequeue":{}}`)
	require.Empty(t, p.step("unpin", func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
		return nil, k.ContractKeeper.UnpinCode(ctx, 1)
	}).err)
	p.execute(q, `{"dequeue":{}}`)
	p.done("queue")
}

func TestKeeperSubMessages(t *testing.T) {
	p := newPair(t)
	id := p.upload(contract(t, "reflect_2_2"))
	one, two := p.create(id, `{}`, stake(1000)), p.create(id, `{}`, stake(50))
	hack := p.create(p.upload(contract(t, "hackatom-3f4cd47c")), `{"verifier":"`+one.String()+`","beneficiary":"`+p.bob.String()+`"}`, stake(20))

	send := func(n int) string {
		return fmt.Sprintf(`{"bank":{"send":{"to_address":"%s","amount":[{"denom":"stake","amount":"%d"}]}}}`, p.bob, n)
	}
	call := func(to sdk.AccAddress, msg string) string {
		b, _ := json.Marshal(map[string]any{"wasm": map[string]any{"execute": map[string]any{"contract_addr": to.String(), "msg": []byte(msg), "funds": []string{}}}})
		return string(b)
	}
	sub := func(id int, msg, on, gas string) string {
		return fmt.Sprintf(`{"reflect_sub_msg":{"msgs":[{"id":%d,"payload":"cGF5","msg":%s,"gas_limit":%s,"reply_on":"%s"}]}}`, id, msg, gas, on)
	}
	require.Empty(t, p.execute(one, `{"reflect_msg":{"msgs":[`+send(5)+`,`+call(hack, `{"release":{}}`)+`]}}`).err)
	n := 0
	endless := call(hack, `{"cpu_loop":{}}`)
	for _, msg := range []string{send(3), send(1 << 30), call(two, `{"reflect_msg":{"msgs":[]}}`), call(hack, `{"panic":{}}`), endless, call(p.bob, `{}`)} {
		for _, on := range []string{"always", "error", "success", "never"} {
			for _, gas := range []string{"null", "100000"} {
				if msg == endless && gas == "null" {
					continue // It never ends without a limit.
				}
				n++
				p.execute(one, sub(n, msg, on, gas))
				p.query(one, fmt.Sprintf(`{"sub_msg_result":{"id":%d}}`, n))
			}
		}
	}
	p.done("submessages")
}

func TestKeeperQueries(t *testing.T) {
	p := newPair(t)
	id := p.upload(contract(t, "reflect_2_2"))
	one := p.create(id, `{}`, stake(1000))
	hack := p.create(p.upload(contract(t, "hackatom-3f4cd47c")), `{"verifier":"`+one.String()+`","beneficiary":"`+p.bob.String()+`"}`, stake(20))
	for _, text := range []string{"abc", "odd text", "no text", "nothing", "no kind", "no code", "no address", "address", "invalid request", "invalid response", "unknown", "panic", "gas"} {
		p.query(one, `{"capitalized":{"text":"`+text+`"}}`)
	}
	smart := func(to, msg string) string {
		b, _ := json.Marshal(map[string]any{"wasm": map[string]any{"smart": map[string]any{"contract_addr": to, "msg": []byte(msg)}}})
		return string(b)
	}
	inner := `{"chain":{"request":` + smart(hack.String(), `{"verifier":{}}`) + `}}`
	for _, request := range []string{
		`{"bank":{"supply":{"denom":"stake"}}}`, `{"bank":{"balance":{"address":"` + one.String() + `","denom":"stake"}}}`, `{"bank":{"all_balances":{"address":"` + one.String() + `"}}}`,
		`{"bank":{"balance":{"address":"<x>","denom":"stake"}}}`, `{"staking":{"bonded_denom":{}}}`, `{"staking":{"all_validators":{}}}`, `{"distribution":{"delegator_withdraw_address":{"delegator_address":"` + one.String() + `"}}}`,
		`{"stargate":{"path":"/cosmos.bank.v1beta1.Query/SupplyOf","data":""}}`, `{"wasm":{"contract_info":{"contract_addr":"` + hack.String() + `"}}}`, `{"wasm":{"code_info":{"code_id":1}}}`,
		`{"wasm":{"code_info":{"code_id":1000}}}`, `{"wasm":{"raw":{"contract_addr":"` + hack.String() + `","key":"Y29uZmln"}}}`, `{"wasm":{"raw":{"contract_addr":"` + hack.String() + `","key":"bm9uZQ=="}}}`,
		smart(hack.String(), `{"verifier":{}}`), smart(hack.String(), `{"nonsense":{}}`), smart(p.bob.String(), `{}`), smart(one.String(), inner), `{"ibc":{"port_id":{}}}`,
	} {
		p.query(one, `{"chain":{"request":`+request+`}}`)
	}
	p.done("queries")
}

// plan is a message to the replier contract, which calls itself with the inner ones.
func plan(id int, what string, inner ...string) string {
	return fmt.Sprintf(`{"msg_id":%d,"set_data_in_exec_and_reply":true,"return_order_in_reply":true,"exec_error":%t,"reply_error":%t,"reply_on_never":%t,"messages":[%s]}`,
		id, what == "exec", what == "reply", what == "never", strings.Join(inner, ","))
}

func TestKeeperReplier(t *testing.T) {
	p := newPair(t)
	id := p.upload(contract(t, "replier"))
	one := p.create(id, `{}`)
	require.Empty(t, p.execute(one, plan(1, "")).err)
	// Three deep, with replies, as in wasmd's TestMultipleReplies: all well, one without a reply, an error in execute, and one in reply
	require.Empty(t, p.execute(one, plan(1, "", plan(2, "", plan(3, "")), plan(4, "", plan(5, "")))).err)
	require.Empty(t, p.execute(one, plan(1, "", plan(2, "", plan(3, "")), plan(4, "never", plan(5, "")))).err)
	require.Empty(t, p.execute(one, plan(1, "", plan(2, "", plan(3, "exec")), plan(4, "", plan(5, "")))).err)
	require.Empty(t, p.execute(one, plan(1, "", plan(2, "reply", plan(3, "")), plan(4, "", plan(5, "")))).err)
	p.done("replier")
}

// ibc_reflect makes a reflect contract for each channel, and has it do what the packets say.
func TestKeeperIBC(t *testing.T) {
	p := newPair(t)
	reflect := p.upload(contract(t, "reflect_2_2"))
	host := p.create(p.upload(contract(t, "ibc_reflect-0b7a4d15")), fmt.Sprintf(`{"reflect_code_id":%d}`, reflect))
	mine := wasmvmtypes.IBCEndpoint{PortID: "wasm." + host.String(), ChannelID: "channel-1"}
	theirs := wasmvmtypes.IBCEndpoint{PortID: "p", ChannelID: "channel-2"}
	ch := wasmvmtypes.IBCChannel{Endpoint: mine, CounterpartyEndpoint: theirs, Order: "ORDER_ORDERED", Version: "ibc-reflect-v1", ConnectionID: "connection-1"}
	// With little gas the meter stops at other numbers (TestIBCWithLittleGas), so these run with enough.
	both := func(name string, ok bool, what func(ctx sdk.Context, k keeper.TestKeepers) (any, error)) after {
		a, b := p.sides[0].do(0, true, what), p.sides[1].do(0, true, what)
		p.compare(name, a, b)
		p.steps[name]++
		require.Equal(t, ok, a.err == "", "%s: %s", name, a.err)
		return a
	}
	both("open", true, func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
		return k.WasmKeeper.OnOpenChannel(ctx, host, (&wasmvmtypes.IBCOpenTry{Channel: ch, CounterpartyVersion: ch.Version}).ToMsg())
	})
	bad := ch
	bad.Order = "ORDER_UNORDERED"
	both("open wrongly", false, func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
		return k.WasmKeeper.OnOpenChannel(ctx, host, (&wasmvmtypes.IBCOpenInit{Channel: bad}).ToMsg())
	})
	both("connect", true, func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
		return nil, k.WasmKeeper.OnConnectChannel(ctx, host, (&wasmvmtypes.IBCOpenConfirm{Channel: ch}).ToMsg())
	})
	accounts := p.query(host, `{"list_accounts":{}}`)
	require.Contains(t, accounts.data, "cosmos1")
	for i, data := range []string{`{"who_am_i":{}}`, `{"balances":{}}`, `{"dispatch":{"msgs":[]}}`, `{"panic":{}}`, `{"return_err":{"text":"no"}}`, `{"return_msgs":{"msgs":[]}}`, `nonsense`} {
		packet := wasmvmtypes.IBCPacket{Data: []byte(data), Src: theirs, Dest: mine, Sequence: uint64(i + 1), Timeout: wasmvmtypes.IBCTimeout{Timestamp: 1 << 62}}
		what := func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
			ack, err := k.WasmKeeper.OnRecvPacket(ctx, host, wasmvmtypes.IBCPacketReceiveMsg{Packet: packet, Relayer: p.bob.String()})
			if err != nil {
				return nil, err
			}
			return []any{ack.Success(), ack.Acknowledgement()}, nil
		}
		a, b := p.sides[0].do(0, true, what), p.sides[1].do(0, true, what)
		p.compare("receive "+data, a, b)
		p.steps["receive"]++
	}
	both("close", true, func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
		return nil, k.WasmKeeper.OnCloseChannel(ctx, host, (&wasmvmtypes.IBCCloseInit{Channel: ch}).ToMsg())
	})
	p.done("IBC")
}

func TestKeeperRefusedCode(t *testing.T) {
	p := newPair(t)
	for _, name := range []string{"corrupted", "contract_oversized", "floaty_2.0"} {
		wasm := contract(t, name)
		what := func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
			_, _, err := k.ContractKeeper.Create(ctx, p.alice, wasm, nil)
			t.Logf("%s: %.300v", name, err)
			return err == nil, nil // The words of a refusal differ.
		}
		a, b := p.sides[0].do(0, false, what), p.sides[1].do(0, false, what)
		t.Logf("%s: libwasmvm %s, compiled %s", name, a.data, b.data)
		if a.data != b.data {
			t.Logf("  the engines don't take the same code")
		}
		if a.data == "false" {
			require.Equal(t, "false", b.data, name)
		}
	}
	_ = wasmvm.WasmCode{}
}
