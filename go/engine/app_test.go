//go:build cgo

package engine

import (
	"encoding/json"
	"fmt"
	"math/rand"
	"strings"
	"testing"
	"time"

	sdklog "cosmossdk.io/log"
	storetypes "cosmossdk.io/store/types"
	abci "github.com/cometbft/cometbft/abci/types"
	cmted25519 "github.com/cometbft/cometbft/crypto/ed25519"
	cmttypes "github.com/cometbft/cometbft/types"
	dbm "github.com/cosmos/cosmos-db"
	"github.com/stretchr/testify/require"

	bam "github.com/cosmos/cosmos-sdk/baseapp"
	"github.com/cosmos/cosmos-sdk/client/flags"
	"github.com/cosmos/cosmos-sdk/crypto/keys/secp256k1"
	simtestutil "github.com/cosmos/cosmos-sdk/testutil/sims"
	sdk "github.com/cosmos/cosmos-sdk/types"
	authtypes "github.com/cosmos/cosmos-sdk/x/auth/types"
	banktypes "github.com/cosmos/cosmos-sdk/x/bank/types"

	wasmapp "github.com/CosmWasm/wasmd/app"
	"github.com/CosmWasm/wasmd/x/wasm/keeper"
	"github.com/CosmWasm/wasmd/x/wasm/types"
)

// chains are two copies of wasmd's own app with the same genesis, one with each engine. They get the same blocks of signed transactions.
type chains struct {
	t    *testing.T
	apps [2]*wasmapp.WasmApp
	key  *secp256k1.PrivKey
	addr sdk.AccAddress
	seq  uint64
	now  time.Time

	blocks, good, bad int
}

const chainID = "testing"

func newChains(t *testing.T, onFault func(*Fault)) *chains {
	vm := original(t)
	c := &chains{t: t, key: secp256k1.GenPrivKeyFromSecret([]byte("a")), now: time.Unix(1_700_000_000, 0).UTC()}
	c.addr = sdk.AccAddress(c.key.PubKey().Address())
	valSet := cmttypes.NewValidatorSet([]*cmttypes.Validator{cmttypes.NewValidator(cmted25519.GenPrivKeyFromSecret([]byte("v")).PubKey(), 1)})
	for i := range c.apps {
		var e types.WasmEngine = vm
		if i == 1 {
			e = onDaemon(t, shared.d, func() storetypes.StoreKey { return c.apps[1].GetKey(types.StoreKey) }, onFault)
		}
		options := simtestutil.AppOptionsMap{flags.FlagHome: t.TempDir()}
		app := wasmapp.NewWasmApp(sdklog.NewNopLogger(), dbm.NewMemDB(), nil, true, options, []keeper.Option{keeper.WithWasmEngine(e)}, bam.SetChainID(chainID))
		c.apps[i] = app
		acc := authtypes.NewBaseAccount(c.addr, c.key.PubKey(), 0, 0)
		genesis, err := wasmapp.GenesisStateWithValSet(app.AppCodec(), app.DefaultGenesis(), valSet, []authtypes.GenesisAccount{acc},
			banktypes.Balance{Address: c.addr.String(), Coins: sdk.NewCoins(stake(1_000_000_000_000))})
		require.NoError(t, err)
		state, err := json.Marshal(genesis)
		require.NoError(t, err)
		params := *simtestutil.DefaultConsensusParams
		block := *params.Block
		block.MaxGas = -1
		params.Block = &block
		_, err = app.InitChain(&abci.RequestInitChain{ChainId: chainID, Time: c.now, ConsensusParams: &params, InitialHeight: 1, AppStateBytes: state})
		require.NoError(t, err)
	}
	c.block()
	return c
}

func (c *chains) tx(gas uint64, msgs ...sdk.Msg) []byte {
	cfg := c.apps[0].TxConfig()
	tx, err := simtestutil.GenSignedMockTx(rand.New(rand.NewSource(int64(c.seq))), cfg, msgs, nil, gas, chainID, []uint64{0}, []uint64{c.seq}, c.key)
	require.NoError(c.t, err)
	c.seq++
	b, err := cfg.TxEncoder()(tx)
	require.NoError(c.t, err)
	return b
}

// block runs transactions on both chains, and compares each result and the hash of the whole state.
func (c *chains) block(txs ...[]byte) []*abci.ExecTxResult {
	c.now = c.now.Add(5 * time.Second)
	var got [2]*abci.ResponseFinalizeBlock
	for i, app := range c.apps {
		r, err := app.FinalizeBlock(&abci.RequestFinalizeBlock{Height: app.LastBlockHeight() + 1, Time: c.now, Txs: txs})
		require.NoError(c.t, err)
		_, err = app.Commit()
		require.NoError(c.t, err)
		got[i] = r
	}
	// A transaction that fails before its messages doesn't use up its number.
	c.seq = c.apps[0].AccountKeeper.GetAccount(c.apps[0].NewContext(true), c.addr).GetSequence()
	c.blocks++
	for i, a := range got[0].TxResults {
		b := got[1].TxResults[i]
		if a.Code == 0 {
			c.good++
			require.Equal(c.t, a, b)
		} else {
			c.bad++
			// The log and the info aren't part of what the nodes agree on.
			require.Equal(c.t, []any{a.Code, a.Codespace, a.Data, a.GasWanted, a.GasUsed}, []any{b.Code, b.Codespace, b.Data, b.GasWanted, b.GasUsed}, "%s\nand here\n%s", a.Log, b.Log)
			require.Equal(c.t, a.Events, b.Events)
		}
	}
	require.Equal(c.t, got[0].AppHash, got[1].AppHash)
	return got[0].TxResults
}

// send runs messages in a block with much gas, and then with less.
func (c *chains) send(ok bool, msgs ...sdk.Msg) *abci.ExecTxResult {
	c.t.Helper()
	r := c.block(c.tx(500_000_000, msgs...))[0]
	require.Equal(c.t, ok, r.Code == 0, r.Log)
	return r
}

func (c *chains) contractOf(r *abci.ExecTxResult) string {
	for _, e := range r.Events {
		if e.Type == "instantiate" {
			for _, a := range e.Attributes {
				if a.Key == "_contract_address" {
					return a.Value
				}
			}
		}
	}
	c.t.Fatal("no contract")
	return ""
}

func TestAppHashes(t *testing.T) {
	c := newChains(t, func(f *Fault) { t.Errorf("fault: %v", f) })
	me := c.addr.String()
	code := map[string]uint64{}
	for i, name := range []string{"cw20_base-750acce3", "hackatom-3f4cd47c", "queue", "reflect_2_2", "replier", "cw20_ics20"} {
		c.send(true, &types.MsgStoreCode{Sender: me, WASMByteCode: contract(t, name)})
		code[name] = uint64(i + 1)
	}
	// Too little gas for the compiler, and code that isn't taken
	queueCode := contract(t, "queue")
	c.block(c.tx(11*uint64(len(queueCode))+80_000, &types.MsgStoreCode{Sender: me, WASMByteCode: queueCode}))
	c.send(false, &types.MsgStoreCode{Sender: me, WASMByteCode: append([]byte("\x00asm\x01\x00\x00\x00"), 0xff)})

	create := func(name, msg string, funds ...sdk.Coin) string {
		return c.contractOf(c.send(true, &types.MsgInstantiateContract{Sender: me, Admin: me, CodeID: code[name], Label: "x", Msg: []byte(msg), Funds: funds}))
	}
	other := sdk.AccAddress(append(make([]byte, 19), 1)).String()
	cw20 := create("cw20_base-750acce3", `{"name":"Token","symbol":"TOK","decimals":6,"initial_balances":[{"address":"`+me+`","amount":"1000000"}]}`)
	queue := create("queue", `{}`)
	reflect := create("reflect_2_2", `{}`, stake(100_000))
	hack := create("hackatom-3f4cd47c", `{"verifier":"`+me+`","beneficiary":"`+other+`"}`, stake(500))
	replier := create("replier", `{}`)

	execute := func(to, msg string, funds ...sdk.Coin) sdk.Msg {
		return &types.MsgExecuteContract{Sender: me, Contract: to, Msg: []byte(msg), Funds: funds}
	}
	inner := func(to, msg string) string {
		b, _ := json.Marshal(map[string]any{"wasm": map[string]any{"execute": map[string]any{"contract_addr": to, "msg": []byte(msg), "funds": []string{}}}})
		return string(b)
	}
	// Messages of all kinds, several in a transaction and in a block, with random gas
	r := rand.New(rand.NewSource(5))
	n := 0
	some := func() sdk.Msg {
		n++
		switch r.Intn(9) {
		case 0:
			return execute(cw20, fmt.Sprintf(`{"transfer":{"recipient":"%s","amount":"%d"}}`, other, r.Intn(3000)))
		case 1:
			return execute(cw20, `{"burn":{"amount":"17"}}`)
		case 2:
			return execute(queue, fmt.Sprintf(`{"enqueue":{"value":%d}}`, r.Intn(1000)))
		case 3:
			return execute(queue, `{"dequeue":{}}`)
		case 4:
			return execute(reflect, `{"reflect_msg":{"msgs":[`+inner(queue, `{"enqueue":{"value":7}}`)+`,{"bank":{"send":{"to_address":"`+other+`","amount":[{"denom":"stake","amount":"3"}]}}}]}}`)
		case 5:
			on := []string{"always", "error", "success", "never"}[r.Intn(4)]
			target := []string{inner(hack, `{"panic":{}}`), inner(queue, `{"dequeue":{}}`), inner(hack, `{"cpu_loop":{}}`), inner(cw20, `{"burn":{"amount":"1"}}`)}[r.Intn(4)]
			return execute(reflect, fmt.Sprintf(`{"reflect_sub_msg":{"msgs":[{"id":%d,"payload":"cGF5","msg":%s,"gas_limit":%d,"reply_on":"%s"}]}}`, n, target, 20_000+r.Intn(200_000), on))
		case 6:
			return execute(replier, plan(1, "", plan(2, "", plan(3, "exec")), plan(4, "reply", plan(5, "")), plan(6, "")))
		case 7:
			return execute(hack, `{"user_errors_in_api_calls":{}}`)
		default:
			return &types.MsgMigrateContract{Sender: me, Contract: hack, CodeID: code["hackatom-3f4cd47c"], Msg: []byte(`{"verifier":"` + me + `"}`)}
		}
	}
	for range 60 {
		var txs [][]byte
		for range 1 + r.Intn(5) {
			msgs := []sdk.Msg{some()}
			for r.Intn(3) == 0 {
				msgs = append(msgs, some())
			}
			gas := uint64(2_000_000)
			if r.Intn(2) == 0 {
				gas = 80_000 + uint64(r.Intn(250_000))
			}
			txs = append(txs, c.tx(gas, msgs...))
		}
		c.block(txs...)
	}
	c.send(true, execute(hack, `{"release":{}}`))
	c.send(false, execute(hack, `{"nonsense":{}}`))

	// Simulations give the same gas, but for storing code.
	msg := execute(cw20, `{"burn":{"amount":"1"}}`)
	var used [2]uint64
	raw := c.tx(0, msg)
	for i, app := range c.apps {
		gas, _, err := app.Simulate(raw)
		require.NoError(t, err)
		used[i] = gas.GasUsed
	}
	require.Equal(t, used[0], used[1])
	c.seq--
	raw = c.tx(0, &types.MsgStoreCode{Sender: me, WASMByteCode: contract(t, "queue")})
	_, _, err := c.apps[0].Simulate(raw)
	require.NoError(t, err)
	_, _, err = c.apps[1].Simulate(raw)
	require.ErrorContains(t, err, "create wasm contract failed")
	c.seq--

	require.Greater(t, c.good, 50)
	require.Greater(t, c.bad, 20)
	t.Logf("%d blocks with the same app hash, %d transactions that succeeded and %d that failed in both", c.blocks, c.good, c.bad)
}

// If the launcher is gone, the handler learns of it before the SDK makes a failed transaction of it.
func TestAppFault(t *testing.T) {
	original(t)
	var faults []*Fault
	c := newChains(t, func(f *Fault) { faults = append(faults, f) })
	c.send(true, &types.MsgStoreCode{Sender: c.addr.String(), WASMByteCode: contract(t, "queue")})
	require.Empty(t, faults)
	shared.d.stop()
	defer func() { require.NoError(t, shared.d.start()) }()
	raw := c.tx(5_000_000, &types.MsgInstantiateContract{Sender: c.addr.String(), CodeID: 1, Label: "x", Msg: []byte(`{}`)})
	app := c.apps[1]
	_, _, err := app.Simulate(raw)
	require.Error(t, err)
	require.Len(t, faults, 1)
	require.False(t, faults[0].Committing)
	res, err := app.FinalizeBlock(&abci.RequestFinalizeBlock{Height: app.LastBlockHeight() + 1, Time: c.now.Add(time.Second), Txs: [][]byte{raw}})
	require.NoError(t, err)
	require.Len(t, faults, 2)
	require.True(t, faults[1].Committing, "Halt would have ended the process here")
	require.NotZero(t, res.TxResults[0].Code)
	require.True(t, strings.Contains(res.TxResults[0].Log, "panic"), res.TxResults[0].Log)
}
