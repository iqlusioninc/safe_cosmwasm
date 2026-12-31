//go:build cgo

package engine

import (
	"errors"
	"math"
	"os"
	"path/filepath"
	"testing"
	"time"

	storetypes "cosmossdk.io/store/types"
	"github.com/stretchr/testify/require"

	"github.com/CosmWasm/wasmd/x/wasm/types"
	wasmvm "github.com/CosmWasm/wasmvm/v2"
	wasmvmtypes "github.com/CosmWasm/wasmvm/v2/types"
)

func caught(what func()) (rec any) {
	defer func() { rec = recover() }()
	what()
	return nil
}

func TestFaults(t *testing.T) {
	b := newBench(t)
	dir, err := os.MkdirTemp("", "cw")
	require.NoError(t, err)
	defer os.RemoveAll(dir)
	d, err := newDaemon(dir, "")
	require.NoError(t, err)
	defer func() { d.stop() }()
	var faults []*Fault
	b.ours = onDaemon(t, d, func() storetypes.StoreKey { return b.keepers.WasmStoreKey }, func(f *Fault) { faults = append(faults, f) })
	sum, ok := b.store(t, contract(t, "queue"))
	require.True(t, ok)
	info := wasmvmtypes.MessageInfo{Sender: b.self.String()}
	start := b.call(b.ours, instantiate(sum, info, []byte(`{}`)), entries{}, math.MaxUint64)
	require.NoError(t, start.err)
	push := execute(sum, info, []byte(`{"enqueue":{"value":1}}`))
	want := b.call(b.vm, push, entries{}, 1<<30)
	require.NoError(t, want.err)
	same := func() { t.Helper(); require.Empty(t, differs(want, b.call(b.ours, push, entries{}, 1<<30))) }
	same()

	// A new launcher behind the same socket: the old connections are dead, and nobody notices.
	d.stop()
	require.NoError(t, d.start())
	same()
	// One that has lost its cache gets the code again.
	d.stop()
	require.NoError(t, os.RemoveAll(filepath.Join(dir, "cache")))
	require.NoError(t, d.start())
	same()
	require.Empty(t, faults)

	// Without a launcher it's a fault: the handler is called, then it panics, and nothing is written.
	d.stop()
	rec := caught(func() { b.call(b.ours, push, entries{}, 1<<30) })
	var f *Fault
	require.IsType(t, f, rec)
	require.Len(t, faults, 1)
	require.Same(t, rec, faults[0])
	rec = caught(func() { b.ours.StoreCode(contract(t, "cyberpunk"), math.MaxUint64) })
	require.IsType(t, f, rec)
	require.NoError(t, d.start())
	same()

	// Code that isn't anywhere
	faults = nil
	none := make(wasmvm.Checksum, 32)
	rec = caught(func() { b.call(b.ours, execute(none, info, nil), entries{}, 1<<30) })
	require.IsType(t, f, rec)
	require.IsType(t, f, caught(func() { b.ours.Pin(none) }))
	require.IsType(t, f, caught(func() { b.ours.AnalyzeCode(none) }))
	require.Len(t, faults, 3)
	_, err = b.ours.GetCode(none)
	require.Error(t, err)
	_, err = b.ours.GetCode(none[:5])
	require.Error(t, err)

	// Code of an old chain: libwasmvm keeps it and lets messages to it fail. Here it isn't taken, and a message to it is a fault. This is a
	// known gap, see the README.
	faults = nil
	old := contract(t, "hackatom_0.7")
	sum, err = b.vm.StoreCodeUnchecked(old)
	require.NoError(t, err)
	_, err = b.ours.StoreCodeUnchecked(old)
	require.ErrorContains(t, err, "code refused")
	require.Empty(t, faults)
	require.IsType(t, f, caught(func() { b.call(b.ours, execute(sum, info, []byte(`{}`)), entries{}, 1<<30) }))
	sum, err = b.vm.StoreCodeUnchecked(contract(t, "queue"))
	require.NoError(t, err)

	// A chain with other prices
	faults = nil
	odd := *b
	g := storetypes.KVGasConfig()
	g.ReadCostFlat++
	odd.ctx = b.ctx.WithKVGasConfig(g)
	require.IsType(t, f, caught(func() { odd.call(b.ours, push, entries{}, 1<<30) }))
	require.ErrorContains(t, faults[0], "prices for the storage")

	// A daemon that isn't the expected one
	_, err = New(Config{Socket: d.socket(), CodeDir: t.TempDir(), StoreKey: b.ours.config.StoreKey, OnFault: Halt, EngineHash: [32]byte{1}})
	require.ErrorContains(t, err, "another compiler")
	_, err = New(Config{Socket: filepath.Join(dir, "nothing"), CodeDir: t.TempDir(), StoreKey: b.ours.config.StoreKey, OnFault: Halt})
	require.Error(t, err)
	_, err = New(Config{Socket: d.socket(), CodeDir: t.TempDir(), StoreKey: b.ours.config.StoreKey})
	require.ErrorContains(t, err, "OnFault")
}

// A fault in a contract that another one asks must not become an answer.
func TestNestedFault(t *testing.T) {
	p := newPair(t)
	id := p.upload(contract(t, "reflect_2_2"))
	one := p.create(id, `{}`)
	hack := p.create(p.upload(contract(t, "hackatom-3f4cd47c")), `{"verifier":"`+p.alice.String()+`","beneficiary":"`+p.bob.String()+`"}`)
	s := p.sides[1]
	info := s.k.WasmKeeper.GetContractInfo(s.ctx, hack)
	code := s.k.WasmKeeper.GetCodeInfo(s.ctx, info.CodeID)
	code.CodeHash = make([]byte, 32)
	s.ctx.KVStore(s.k.WasmStoreKey).Set(types.GetCodeKey(info.CodeID), s.k.EncodingConfig.Codec.MustMarshal(code))
	rec := caught(func() {
		s.k.WasmKeeper.QuerySmart(s.ctx, one, []byte(`{"chain":{"request":{"wasm":{"smart":{"contract_addr":"`+hack.String()+`","msg":"e30="}}}}}`))
	})
	var f *Fault
	require.IsType(t, f, rec)
}

func TestUnsupported(t *testing.T) {
	b := newBench(t)
	wasm := contract(t, "queue")
	_, cost, err := b.ours.SimulateStoreCode(wasm, math.MaxUint64)
	require.ErrorIs(t, err, ErrUnsupported)
	_, want, err := b.vm.SimulateStoreCode(wasm, math.MaxUint64)
	require.NoError(t, err)
	require.Equal(t, want, cost)
	m, err := b.ours.GetMetrics()
	require.ErrorIs(t, err, ErrUnsupported)
	require.Nil(t, m)
	p, err := b.ours.GetPinnedMetrics()
	require.ErrorIs(t, err, ErrUnsupported)
	require.Nil(t, p)

	// StoreCode costs the same, and is out of gas at the same limit.
	for _, limit := range []uint64{math.MaxUint64, want, want - 1, 0} {
		s1, c1, e1 := b.vm.StoreCode(wasm, limit)
		s2, c2, e2 := b.ours.StoreCode(wasm, limit)
		require.Equal(t, s1, s2)
		require.Equal(t, c1, c2)
		require.Equal(t, errors.As(e1, &wasmvmtypes.OutOfGasError{}), errors.As(e2, &wasmvmtypes.OutOfGasError{}))
		require.Equal(t, e1 == nil, e2 == nil)
	}
	require.NoError(t, b.ours.Pin(s(b.vm.StoreCodeUnchecked(wasm))))
}

func s(sum wasmvm.Checksum, err error) wasmvm.Checksum {
	if err != nil {
		panic(err)
	}
	return sum
}

// Many goroutines at once, as for a node's queries
func TestAtOnce(t *testing.T) {
	b := newBench(t)
	sum, ok := b.store(t, contract(t, "queue"))
	require.True(t, ok)
	m := execute(sum, wasmvmtypes.MessageInfo{Sender: b.self.String()}, []byte(`{"enqueue":{"value":1}}`))
	want := b.call(b.vm, m, entries{}, 1<<30)
	out := make(chan string)
	begin := time.Now()
	for range 6 {
		go func() {
			said := ""
			for range 20 {
				said += differs(want, b.call(b.ours, m, entries{}, 1<<30))
			}
			out <- said
		}()
	}
	for range 6 {
		require.Empty(t, <-out)
	}
	t.Logf("120 calls from 6 goroutines in %v", time.Since(begin))
}
