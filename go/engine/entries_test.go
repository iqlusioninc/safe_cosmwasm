//go:build cgo

package engine

import (
	"fmt"
	"math/rand"
	"strings"
	"testing"

	"github.com/stretchr/testify/require"

	sdk "github.com/cosmos/cosmos-sdk/types"

	"github.com/CosmWasm/wasmd/x/wasm/types"
	wasmvm "github.com/CosmWasm/wasmvm/v2"
	wasmvmtypes "github.com/CosmWasm/wasmvm/v2/types"
)

func ibc[M, R any](name string, sum wasmvm.Checksum, msg M,
	of func(types.WasmEngine) func(wasmvm.Checksum, wasmvmtypes.Env, M, wasmvm.KVStore, wasmvm.GoAPI, wasmvm.Querier, wasmvm.GasMeter, uint64, wasmvmtypes.UFraction) (R, uint64, error),
) message {
	return message{name: name, ibc: true, run: func(e types.WasmEngine, env wasmvmtypes.Env, s wasmvm.KVStore, q wasmvm.Querier, g wasmvm.GasMeter, l uint64) (any, uint64, error) {
		return of(e)(sum, env, msg, s, api, q, g, l, deserCost)
	}}
}

// All entry points of all contracts, with messages that some contract knows and others that none does
func everyMessage(sum wasmvm.Checksum, alice, bob string) []message {
	info := wasmvmtypes.MessageInfo{Sender: alice, Funds: wasmvmtypes.Array[wasmvmtypes.Coin]{{Denom: "stake", Amount: "5"}}}
	var all []message
	add := func(m message, name string) { m.name += " " + name; all = append(all, m) }
	for _, msg := range []string{
		`{}`, `{"count":17}`, `{"verifier":"` + alice + `","beneficiary":"` + bob + `"}`, `{"reflect_code_id":7}`, `{"admins":["` + alice + `"],"mutable":true}`,
		`{"name":"Token","symbol":"TOK","decimals":6,"initial_balances":[{"address":"` + alice + `","amount":"1000"}]}`, `{"verifier":"x","beneficiary":"y"}`,
	} {
		add(instantiate(sum, info, []byte(msg)), msg)
	}
	for _, msg := range []string{
		`{"release":{}}`, `{"panic":{}}`, `{"increment":{}}`, `{"enqueue":{"value":42}}`, `{"allocate_large_memory":{"pages":600}}`, `{"user_errors_in_api_calls":{}}`,
		`{"transfer":{"recipient":"x","amount":"1"}}`, `{"unreachable":{}}`, `{"noop":{}}`, `{"debug":{}}`, `{"argon2":{"mem_cost":64,"time_cost":2}}`, ``, `[`,
	} {
		add(execute(sum, info, []byte(msg)), msg)
	}
	for _, msg := range []string{
		`{"verifier":{}}`, `{"get_count":{}}`, `{"other_balance":{"address":"` + bob + `"}}`, `{"config":{}}`, `{"recurse":{"depth":2,"work":3}}`, `{"mirror_env":{}}`, `{"denoms":{}}`,
		`{"chain":{"request":{"bank":{"supply":{"denom":"stake"}}}}}`, `{"chain":{"request":{"wasm":{"smart":{"contract_addr":"` + bob + `","msg":"e30="}}}}}`,
		`{"chain":{"request":{"wasm":{"raw":{"contract_addr":"<&>\"","key":"e30="}}}}}`, `{"chain":{"request":{"wasm":{"code_info":{"code_id":99}}}}}`,
		`{"chain":{"request":{"wasm":{"code_info":{"code_id":0}}}}}`, `{"chain":{"request":{"stargate":{"path":"/a<b>","data":""}}}}`,
		`{"chain":{"request":{"staking":{"bonded_denom":{}}}}}`, `{"capitalized":{"text":"a"}}`, `0`,
	} {
		add(query(sum, []byte(msg)), msg)
	}
	version := uint64(3)
	for _, msg := range []string{`{}`, `{"verifier":"` + bob + `"}`} {
		add(message{name: "migrate", run: func(e types.WasmEngine, env wasmvmtypes.Env, s wasmvm.KVStore, q wasmvm.Querier, g wasmvm.GasMeter, l uint64) (any, uint64, error) {
			return e.Migrate(sum, env, []byte(msg), s, api, q, g, l, deserCost)
		}}, msg)
		for _, old := range []*uint64{nil, &version} {
			add(message{name: "migrate with info", run: func(e types.WasmEngine, env wasmvmtypes.Env, s wasmvm.KVStore, q wasmvm.Querier, g wasmvm.GasMeter, l uint64) (any, uint64, error) {
				return e.MigrateWithInfo(sum, env, []byte(msg), wasmvmtypes.MigrateInfo{Sender: alice, OldMigrateVersion: old}, s, api, q, g, l, deserCost)
			}}, msg)
		}
	}
	for _, msg := range []string{`{"steal_funds":{"recipient":"` + bob + `","amount":[]}}`, `{}`} {
		add(message{name: "sudo", run: func(e types.WasmEngine, env wasmvmtypes.Env, s wasmvm.KVStore, q wasmvm.Querier, g wasmvm.GasMeter, l uint64) (any, uint64, error) {
			return e.Sudo(sum, env, []byte(msg), s, api, q, g, l, deserCost)
		}}, msg)
	}
	for _, result := range []wasmvmtypes.SubMsgResult{{Ok: &wasmvmtypes.SubMsgResponse{Data: []byte("x")}}, {Err: "codespace: wasm, code: 5"}} {
		reply := wasmvmtypes.Reply{ID: 1, GasUsed: 7, Payload: []byte("p"), Result: result}
		add(message{name: "reply", run: func(e types.WasmEngine, env wasmvmtypes.Env, s wasmvm.KVStore, q wasmvm.Querier, g wasmvm.GasMeter, l uint64) (any, uint64, error) {
			return e.Reply(sum, env, reply, s, api, q, g, l, deserCost)
		}}, "")
	}
	one, two := wasmvmtypes.IBCEndpoint{PortID: "p", ChannelID: "channel-1"}, wasmvmtypes.IBCEndpoint{PortID: "q", ChannelID: "channel-2"}
	for _, order := range []string{"ORDER_ORDERED", "ORDER_UNORDERED"} {
		ch := wasmvmtypes.IBCChannel{Endpoint: one, CounterpartyEndpoint: two, Order: order, Version: "ibc-reflect-v1", ConnectionID: "connection-7"}
		open, try := wasmvmtypes.IBCOpenInit{Channel: ch}, wasmvmtypes.IBCOpenTry{Channel: ch, CounterpartyVersion: "ibc-reflect-v1"}
		add(ibc("ibc open", sum, open.ToMsg(), func(e types.WasmEngine) func(wasmvm.Checksum, wasmvmtypes.Env, wasmvmtypes.IBCChannelOpenMsg, wasmvm.KVStore, wasmvm.GoAPI, wasmvm.Querier, wasmvm.GasMeter, uint64, wasmvmtypes.UFraction) (*wasmvmtypes.IBCChannelOpenResult, uint64, error) {
			return e.IBCChannelOpen
		}), "init "+order)
		add(ibc("ibc open", sum, try.ToMsg(), func(e types.WasmEngine) func(wasmvm.Checksum, wasmvmtypes.Env, wasmvmtypes.IBCChannelOpenMsg, wasmvm.KVStore, wasmvm.GoAPI, wasmvm.Querier, wasmvm.GasMeter, uint64, wasmvmtypes.UFraction) (*wasmvmtypes.IBCChannelOpenResult, uint64, error) {
			return e.IBCChannelOpen
		}), "try "+order)
		ack, end := wasmvmtypes.IBCOpenAck{Channel: ch, CounterpartyVersion: "ibc-reflect-v1"}, wasmvmtypes.IBCCloseInit{Channel: ch}
		add(ibc("ibc connect", sum, ack.ToMsg(), func(e types.WasmEngine) func(wasmvm.Checksum, wasmvmtypes.Env, wasmvmtypes.IBCChannelConnectMsg, wasmvm.KVStore, wasmvm.GoAPI, wasmvm.Querier, wasmvm.GasMeter, uint64, wasmvmtypes.UFraction) (*wasmvmtypes.IBCBasicResult, uint64, error) {
			return e.IBCChannelConnect
		}), order)
		add(ibc("ibc close", sum, end.ToMsg(), func(e types.WasmEngine) func(wasmvm.Checksum, wasmvmtypes.Env, wasmvmtypes.IBCChannelCloseMsg, wasmvm.KVStore, wasmvm.GoAPI, wasmvm.Querier, wasmvm.GasMeter, uint64, wasmvmtypes.UFraction) (*wasmvmtypes.IBCBasicResult, uint64, error) {
			return e.IBCChannelClose
		}), order)
	}
	p := wasmvmtypes.IBCPacket{Data: []byte(`{"who_am_i":{}}`), Src: two, Dest: one, Sequence: 3, Timeout: wasmvmtypes.IBCTimeout{Timestamp: 1 << 60}}
	relayer := wasmvmtypes.IBCAcknowledgement{Data: []byte(`{"ok":{}}`)}
	add(ibc("ibc receive", sum, wasmvmtypes.IBCPacketReceiveMsg{Packet: p, Relayer: bob}, func(e types.WasmEngine) func(wasmvm.Checksum, wasmvmtypes.Env, wasmvmtypes.IBCPacketReceiveMsg, wasmvm.KVStore, wasmvm.GoAPI, wasmvm.Querier, wasmvm.GasMeter, uint64, wasmvmtypes.UFraction) (*wasmvmtypes.IBCReceiveResult, uint64, error) {
		return e.IBCPacketReceive
	}), "")
	add(ibc("ibc ack", sum, wasmvmtypes.IBCPacketAckMsg{Acknowledgement: relayer, OriginalPacket: p, Relayer: bob}, func(e types.WasmEngine) func(wasmvm.Checksum, wasmvmtypes.Env, wasmvmtypes.IBCPacketAckMsg, wasmvm.KVStore, wasmvm.GoAPI, wasmvm.Querier, wasmvm.GasMeter, uint64, wasmvmtypes.UFraction) (*wasmvmtypes.IBCBasicResult, uint64, error) {
		return e.IBCPacketAck
	}), "")
	add(ibc("ibc timeout", sum, wasmvmtypes.IBCPacketTimeoutMsg{Packet: p, Relayer: bob}, func(e types.WasmEngine) func(wasmvm.Checksum, wasmvmtypes.Env, wasmvmtypes.IBCPacketTimeoutMsg, wasmvm.KVStore, wasmvm.GoAPI, wasmvm.Querier, wasmvm.GasMeter, uint64, wasmvmtypes.UFraction) (*wasmvmtypes.IBCBasicResult, uint64, error) {
		return e.IBCPacketTimeout
	}), "")
	add(ibc("ibc source callback", sum, wasmvmtypes.IBCSourceCallbackMsg{Timeout: &wasmvmtypes.IBCTimeoutCallbackMsg{Packet: p, Relayer: bob}}, func(e types.WasmEngine) func(wasmvm.Checksum, wasmvmtypes.Env, wasmvmtypes.IBCSourceCallbackMsg, wasmvm.KVStore, wasmvm.GoAPI, wasmvm.Querier, wasmvm.GasMeter, uint64, wasmvmtypes.UFraction) (*wasmvmtypes.IBCBasicResult, uint64, error) {
		return e.IBCSourceCallback
	}), "")
	add(ibc("ibc destination callback", sum, wasmvmtypes.IBCDestinationCallbackMsg{Ack: relayer, Packet: p}, func(e types.WasmEngine) func(wasmvm.Checksum, wasmvmtypes.Env, wasmvmtypes.IBCDestinationCallbackMsg, wasmvm.KVStore, wasmvm.GoAPI, wasmvm.Querier, wasmvm.GasMeter, uint64, wasmvmtypes.UFraction) (*wasmvmtypes.IBCBasicResult, uint64, error) {
		return e.IBCDestinationCallback
	}), "")
	return all
}

func TestEveryEntryPoint(t *testing.T) {
	b := newBench(t)
	all := contracts(t)
	alice, bob := sdk.AccAddress(make([]byte, 20)).String(), sdk.AccAddress(append(make([]byte, 19), 1)).String()
	// IBC messages have a test of their own for little gas, see TestIBCWithLittleGas.
	var c tally
	taken, left := 0, []string{}
	r := rand.New(rand.NewSource(3))
	for _, name := range sortedNames(all) {
		sum, ok := b.store(t, all[name])
		if !ok {
			left = append(left, name)
			continue
		}
		taken++
		want, err := b.vm.AnalyzeCode(sum)
		require.NoError(t, err)
		got, err := b.ours.AnalyzeCode(sum)
		require.NoError(t, err)
		require.Equal(t, want, got, name)
		code, err := b.ours.GetCode(sum)
		require.NoError(t, err)
		require.Equal(t, wasmvm.WasmCode(all[name]), code)

		state := entries{}
		for _, m := range everyMessage(sum, alice, bob) {
			cuts := 2
			if m.ibc {
				cuts = 0
			}
			e := b.both(&c, name+" "+m.name, m, state, r, cuts)
			if e.err == nil && len(e.storage) > 0 && strings.HasPrefix(e.response, `{"ok"`) {
				state = e.storage
			}
		}
	}
	t.Logf("%d contracts, and %d that one of the engines doesn't take: %v", taken, len(left), left)
	c.report(t, "every entry point")
}

// For IBC messages wasmd passes a gas meter that isn't multiplied (x/wasm/keeper/relay.go), so libwasmvm counts one CosmWasm gas for
// one SDK gas of storage. The launcher counts 140,000, as for all else. With enough gas nothing shows that. With too little, both have to end
// so that wasmd runs out of gas, but the meter may stop at another number.
func TestIBCWithLittleGas(t *testing.T) {
	b := newBench(t)
	r := rand.New(rand.NewSource(4))
	calls, fails, other := 0, 0, 0
	for _, name := range []string{"ibc_reflect-0b7a4d15", "ibc_reflect_send", "ibc_callbacks-cec6cbfb", "cw20_ics20"} {
		sum, ok := b.store(t, contract(t, name))
		require.True(t, ok, name)
		for _, m := range everyMessage(sum, b.self.String(), b.self.String()) {
			if !m.ibc {
				continue
			}
			full := b.call(b.vm, m, entries{}, 1<<40)
			for range 8 {
				gas := uint64(r.Int63n(int64(full.consumed) + 1))
				want, got := b.call(b.vm, m, entries{}, gas), b.call(b.ours, m, entries{}, gas)
				calls++
				require.Equal(t, want.consumed >= gas, got.consumed >= gas, "%s %s with %d", name, m.name, gas)
				if want.consumed >= gas {
					fails++
					if want.consumed != got.consumed {
						other++
					}
				} else {
					require.Empty(t, differs(want, got), fmt.Sprint(name, m.name, gas))
				}
			}
		}
	}
	t.Logf("%d calls, %d ran out of gas in both, %d of these with another number on the meter", calls, fails, other)
}
