package engine

import (
	"bytes"
	"encoding/binary"
	"errors"
	"net"
	"path/filepath"
	"testing"
	"time"

	cmtproto "github.com/cometbft/cometbft/proto/tendermint/types"
	"github.com/stretchr/testify/require"

	"cosmossdk.io/log"
	sdk "github.com/cosmos/cosmos-sdk/types"
	wasmvmtypes "github.com/CosmWasm/wasmvm/v2/types"
)

func TestWireHelloV2AndDial(t *testing.T) {
	// Verify Hello frame bytes match crates/launcher/src/protocol.rs:
	// [5, 0, 0, 0, 1, 2, 0, 0, 0]
	o := newFrame(tagHello)
	o.u32(version)
	binary.LittleEndian.PutUint32(o.b, uint32(len(o.b)-4))
	require.Equal(t, []byte{5, 0, 0, 0, 1, 2, 0, 0, 0}, o.b)

	// Dial against a mock Unix socket speaking protocol v2.
	sock := filepath.Join(t.TempDir(), "cw.sock")
	ln, err := net.Listen("unix", sock)
	require.NoError(t, err)
	defer ln.Close()

	wantHash := [32]byte{}
	for i := range wantHash {
		wantHash[i] = byte(i + 1)
	}
	serve := func(replyVersion uint32) {
		c, err := ln.Accept()
		if err != nil {
			return
		}
		defer c.Close()
		var buf [9]byte
		_, err = c.Read(buf[:])
		if err != nil {
			return
		}
		w := newFrame(tagWelcome)
		w.u32(replyVersion)
		w.b = append(w.b, wantHash[:]...)
		binary.LittleEndian.PutUint32(w.b, uint32(len(w.b)-4))
		_, _ = c.Write(w.b)
	}

	done := make(chan struct{})
	go func() {
		defer close(done)
		serve(version)
	}()
	k, err := dial(sock, 5*time.Second)
	require.NoError(t, err)
	require.Equal(t, wantHash, k.engine)
	k.close()
	<-done

	// Reject protocol v1 launcher.
	done = make(chan struct{})
	go func() {
		defer close(done)
		serve(1)
	}()
	_, err = dial(sock, 5*time.Second)
	require.ErrorContains(t, err, "another version")
	<-done
}

func TestWireRunLaneV2(t *testing.T) {
	var code [32]byte
	for i := range code {
		code[i] = 0xab
	}
	build := func(entry, lane byte) []byte {
		o := newFrame(tagRun)
		o.b = append(o.b, code[:]...)
		o.u8(entry)
		o.u32(1)
		o.bytes([]byte("{}"))
		o.u64(123456)
		o.u32(33)
		o.u8(lane)
		binary.LittleEndian.PutUint32(o.b, uint32(len(o.b)-4))
		return o.b
	}

	raw := build(entryExecute, laneQuery)
	// [u32 len][tag=3][32 code][u8 entry][u32 count=1][u32 2]["{}"][u64 gas][u32 prefix][u8 lane]
	wantLen := 1 + 32 + 1 + 4 + 4 + 2 + 8 + 4 + 1
	require.Equal(t, uint32(wantLen), binary.LittleEndian.Uint32(raw[:4]))
	require.Equal(t, byte(tagRun), raw[4])
	require.Equal(t, laneQuery, raw[len(raw)-1])

	rawCons := build(entryExecute, laneConsensus)
	require.Equal(t, laneConsensus, rawCons[len(rawCons)-1])
}

func TestCommittingAndLane(t *testing.T) {
	base := sdk.NewContext(nil, cmtproto.Header{}, false, log.NewNopLogger())

	tests := []struct {
		name       string
		ctx        sdk.Context
		entry      byte
		committing bool
		lane       byte
	}{
		{"finalize execute", base.WithExecMode(sdk.ExecModeFinalize), entryExecute, true, laneConsensus},
		{"finalize internal query", base.WithExecMode(sdk.ExecModeFinalize), entryQuery, true, laneConsensus},
		{"finalize with checkTx", base.WithExecMode(sdk.ExecModeFinalize).WithIsCheckTx(true), entryExecute, false, laneQuery},
		{"finalize with reCheckTx", base.WithExecMode(sdk.ExecModeFinalize).WithIsReCheckTx(true), entryExecute, false, laneQuery},
		{"simulate execute", base.WithExecMode(sdk.ExecModeSimulate), entryExecute, false, laneQuery},
		{"simulate query", base.WithExecMode(sdk.ExecModeSimulate), entryQuery, false, laneQuery},
		{"check execute", base.WithExecMode(sdk.ExecModeCheck), entryExecute, false, laneConsensus},
		{"check with isCheckTx", base.WithExecMode(sdk.ExecModeCheck).WithIsCheckTx(true), entryExecute, false, laneQuery},
		{"recheck", base.WithExecMode(sdk.ExecModeReCheck), entryExecute, false, laneQuery},
		{"prepare proposal", base.WithExecMode(sdk.ExecModePrepareProposal), entryExecute, false, laneConsensus},
		{"process proposal", base.WithExecMode(sdk.ExecModeProcessProposal), entryExecute, false, laneConsensus},
		{"vote extension", base.WithExecMode(sdk.ExecModeVoteExtension), entryExecute, false, laneConsensus},
		{"verify vote extension", base.WithExecMode(sdk.ExecModeVerifyVoteExtension), entryExecute, false, laneConsensus},
		{"rpc query context (checkTx=true)", base.WithIsCheckTx(true), entryQuery, false, laneQuery},
		{"standalone query context", base, entryQuery, false, laneQuery},
	}

	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			require.Equal(t, tc.committing, committing(tc.ctx), "committing")
			require.Equal(t, tc.lane, laneOf(tc.entry, tc.ctx), "lane")
		})
	}
}

func TestReplyAndLast(t *testing.T) {
	var resp wasmvmtypes.ContractResult
	report := wasmvmtypes.GasReport{Limit: 10_000, Remaining: 9_000, UsedInternally: 1_000}
	cost := wasmvmtypes.UFraction{Numerator: 2, Denominator: 1}
	data := []byte(`{"ok":{"messages":[],"data":null,"attributes":[],"events":[]}}`)
	err := deserialize(10_000, cost, &report, data, &resp)
	require.NoError(t, err)
	require.NotNil(t, resp.Ok)
	require.Equal(t, uint64(1_000+2*len(data)), report.UsedInternally)
	require.Equal(t, uint64(9_000-2*len(data)), report.Remaining)

	var buf bytes.Buffer
	for _, n := range []uint64{100, 20, 10, 15} {
		require.NoError(t, binary.Write(&buf, binary.LittleEndian, n))
	}
	l, ok := readLast(buf.Bytes())
	require.True(t, ok)
	at, over := l.over(120)
	require.True(t, over)
	require.Equal(t, uint64(25), at)

	_, ok = readLast([]byte{1, 2, 3})
	require.False(t, ok)
}

func TestRustJSON(t *testing.T) {
	res := rustJSON(wasmvmtypes.QuerierResult{
		Ok: &wasmvmtypes.QueryResult{Ok: []byte("hi")},
	})
	require.Equal(t, `{"ok":{"ok":"aGk="}}`, string(res))

	resErr := rustJSON(wasmvmtypes.QuerierResult{
		Ok: &wasmvmtypes.QueryResult{Err: "bad <tag> & \"q\""},
	})
	require.Equal(t, `{"ok":{"error":"bad <tag> & \"q\""}}`, string(resErr))

	// Invalid UTF-8 gets replaced with U+FFFD.
	got := userError(errors.New("a\xffb"))
	require.Equal(t, "a\uFFFDb", string(got))
}
