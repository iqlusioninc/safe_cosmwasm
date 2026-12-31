// Package engine runs CosmWasm contracts for wasmd with the proved compiler and host of this repository, through the daemon of
// crates/launcher. It has no cgo. Nothing in this package is proved.
package engine

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"time"

	storetypes "cosmossdk.io/store/types"

	"github.com/CosmWasm/wasmd/x/wasm/types"
	wasmvm "github.com/CosmWasm/wasmvm/v2"
	wasmvmtypes "github.com/CosmWasm/wasmvm/v2/types"
)

var _ types.WasmEngine = (*Engine)(nil)

// Config is the operator's part.
type Config struct {
	// Socket is the launcher's.
	Socket string
	// CodeDir keeps the contracts' code. The launcher has its own copy, but no way to ask for it. Only this user may enter it.
	CodeDir string
	// StoreKey gives the key of the wasm module's store. Reads and writes go around the gas meter with it, see the README. It is a
	// function because an app often makes its keys after the options for wasmd's keeper.
	StoreKey func() storetypes.StoreKey
	// OnFault is called when this node could not run something, before the engine panics. It has to stop a node that would commit
	// otherwise, as [Halt] does, because the SDK turns a panic into a failed transaction.
	OnFault func(*Fault)

	// EngineHash is what the launcher has to say of its compiler and host. All zeros: anything is taken.
	EngineHash [32]byte
	// GasMultiplier is the CosmWasm gas for one SDK gas, as in the launcher's prices. 0 means wasmd's 140,000.
	GasMultiplier uint64
	// GasConfig is what the launcher's prices were made from. All zeros mean the SDK's own.
	GasConfig storetypes.GasConfig
	// Attempts is how often something is tried before it is a fault. 0 means 3.
	Attempts int
	// Silence is how long the launcher may say nothing. A trap takes it dozens of runs. 0 means 10 minutes.
	Silence time.Duration
	// Debug writes the contracts' debug messages to the context's logger.
	Debug bool
}

// Engine is wasmd's WasmEngine. It may be used by many goroutines at once.
type Engine struct {
	config Config

	lock    sync.Mutex
	idle    []*conn
	reports map[[32]byte]wasmvmtypes.AnalysisReport
}

const mostIdle = 16

// New connects to the launcher, and fails if it isn't there or isn't the expected one.
func New(config Config) (*Engine, error) {
	if config.OnFault == nil {
		return nil, errors.New("OnFault has to be set: a fault that is taken for a failed message splits the chain")
	}
	if config.StoreKey == nil {
		return nil, errors.New("StoreKey has to be set")
	}
	if config.GasMultiplier == 0 {
		config.GasMultiplier = types.DefaultGasMultiplier
	}
	if config.GasConfig == (storetypes.GasConfig{}) {
		config.GasConfig = storetypes.KVGasConfig()
	}
	if config.Attempts <= 0 {
		config.Attempts = 3
	}
	if config.Silence <= 0 {
		config.Silence = 10 * time.Minute
	}
	if err := os.MkdirAll(config.CodeDir, 0o700); err != nil {
		return nil, err
	}
	e := &Engine{config: config, reports: map[[32]byte]wasmvmtypes.AnalysisReport{}}
	k, err := e.connect(true)
	if err != nil {
		return nil, err
	}
	e.release(k)
	return e, nil
}

// connect gives an idle connection or a new one. A contract's query that runs another contract needs one of its own.
func (e *Engine) connect(fresh bool) (*conn, error) {
	e.lock.Lock()
	if fresh {
		for _, k := range e.idle {
			k.close()
		}
		e.idle = nil
	}
	if n := len(e.idle); n > 0 {
		k := e.idle[n-1]
		e.idle = e.idle[:n-1]
		e.lock.Unlock()
		return k, nil
	}
	e.lock.Unlock()
	k, err := dial(e.config.Socket, e.config.Silence)
	if err != nil {
		return nil, fmt.Errorf("launcher: %w", err)
	}
	if e.config.EngineHash != ([32]byte{}) && k.engine != e.config.EngineHash {
		k.close()
		return nil, fmt.Errorf("the launcher has another compiler, host or setting: engine %x", k.engine)
	}
	return k, nil
}

func (e *Engine) release(k *conn) {
	e.lock.Lock()
	defer e.lock.Unlock()
	if len(e.idle) < mostIdle {
		e.idle = append(e.idle, k)
	} else {
		k.close()
	}
}

// Cleanup closes the connections. The launcher keeps running.
func (e *Engine) Cleanup() {
	e.lock.Lock()
	defer e.lock.Unlock()
	for _, k := range e.idle {
		k.close()
	}
	e.idle = nil
}

// refusal is the launcher's no to code. It is the same on all nodes with the same settings.
type refusal struct {
	reason uint16
	text   string
}

func (r *refusal) Error() string {
	return fmt.Sprintf("code refused (reason %d): %s", r.reason, r.text)
}

var errUnknownCode = errors.New("the launcher doesn't have this code")

func readFault(i *in) error {
	kind, text := i.u8(), string(i.bytes())
	if err := i.done(); err != nil {
		return err
	}
	names := []string{"no such code", "a process took too long", "a process is broken", "two runs didn't read the same", "too many runs at once", "the client", "the machine"}
	if kind == 0 {
		return errUnknownCode
	}
	if int(kind) >= len(names) {
		return errFrame
	}
	return fmt.Errorf("launcher: %s: %s", names[kind], text)
}

// again tries something a few times. Only what isn't a refusal is tried again.
func (e *Engine) again(try func(fresh bool) error) error {
	var err error
	for i := range e.config.Attempts {
		if i > 0 {
			time.Sleep(50 * time.Millisecond << (2 * min(i, 6)))
		}
		var no *refusal
		if err = try(i > 0); err == nil || errors.As(err, &no) {
			return err
		}
	}
	return err
}

// put gives the launcher the code, and remembers what it says of it.
func (e *Engine) put(code []byte, checked bool) (wasmvm.Checksum, error) {
	want := sha256.Sum256(code)
	err := e.again(func(fresh bool) error {
		k, err := e.connect(fresh)
		if err != nil {
			return err
		}
		o := newFrame(tagStore)
		if checked {
			o.u8(1)
		} else {
			o.u8(0)
		}
		o.bytes(code)
		tag, i, err := k.ask(o)
		if err != nil {
			k.close()
			return err
		}
		switch tag {
		case tagStored:
			hash := i.take(32)
			entries, capabilities := i.blobs(), i.blobs()
			ibc := i.flag()
			var migrate *uint64
			if i.flag() {
				n := i.u64()
				migrate = &n
			}
			if i.done() != nil || !bytes.Equal(hash, want[:]) {
				k.close()
				return errFrame
			}
			e.release(k)
			// cosmwasm-vm 2.3.7 leaves out the two callbacks (static_analysis.rs, Entrypoint).
			entries = slices.DeleteFunc(entries, func(b []byte) bool {
				return string(b) == "ibc_source_callback" || string(b) == "ibc_destination_callback"
			})
			names := func(all [][]byte) []string {
				out := make([]string, len(all))
				for i, b := range all {
					out[i] = string(b)
				}
				slices.Sort(out)
				return out
			}
			e.lock.Lock()
			defer e.lock.Unlock()
			e.reports[want] = wasmvmtypes.AnalysisReport{
				HasIBCEntryPoints:    ibc,
				RequiredCapabilities: strings.Join(names(capabilities), ","),
				// wasmvm splits a joined text, so no entry points are one with an empty name there.
				Entrypoints:            strings.Split(strings.Join(names(entries), ","), ","),
				ContractMigrateVersion: migrate,
			}
			return nil
		case tagRefused:
			b := i.take(2)
			text := string(i.bytes())
			if i.done() != nil {
				k.close()
				return errFrame
			}
			e.release(k)
			return &refusal{reason: uint16(b[0]) | uint16(b[1])<<8, text: text}
		case tagFault:
			err := readFault(i)
			e.release(k)
			return err
		}
		k.close()
		return errFrame
	})
	if err != nil {
		return nil, err
	}
	return want[:], nil
}

func compileCost(code wasmvm.WasmCode) uint64 {
	const costPerByte uint64 = 3 * 140_000 // as in wasmvm
	return costPerByte * uint64(len(code))
}

func (e *Engine) store(code wasmvm.WasmCode, checked bool) (wasmvm.Checksum, error) {
	checksum, err := e.put(code, checked)
	if err == nil {
		err = e.keep(checksum, code)
	}
	if err != nil {
		var no *refusal
		if !errors.As(err, &no) {
			// The context isn't known here. In CheckTx wasmd doesn't store code.
			e.fail(err, true)
		}
		return nil, err
	}
	return checksum, nil
}

// StoreCode checks and compiles the code, and keeps it. The gas is wasmvm's.
func (e *Engine) StoreCode(code wasmvm.WasmCode, gasLimit uint64) (wasmvm.Checksum, uint64, error) {
	cost := compileCost(code)
	if gasLimit < cost {
		return nil, cost, wasmvmtypes.OutOfGasError{}
	}
	checksum, err := e.store(code, true)
	return checksum, cost, err
}

// StoreCodeUnchecked is for code that the chain already has. The launcher still refuses what it can't compile.
func (e *Engine) StoreCodeUnchecked(code wasmvm.WasmCode) (wasmvm.Checksum, error) {
	return e.store(code, false)
}

// SimulateStoreCode isn't supported, as the launcher can't check code without keeping it for ever.
func (e *Engine) SimulateStoreCode(code wasmvm.WasmCode, gasLimit uint64) (wasmvm.Checksum, uint64, error) {
	cost := compileCost(code)
	if gasLimit < cost {
		return nil, cost, wasmvmtypes.OutOfGasError{}
	}
	return nil, cost, fmt.Errorf("SimulateStoreCode: %w", ErrUnsupported)
}

func (e *Engine) path(checksum wasmvm.Checksum) string {
	return filepath.Join(e.config.CodeDir, hex.EncodeToString(checksum)+".wasm")
}

func (e *Engine) keep(checksum wasmvm.Checksum, code []byte) error {
	if have, err := e.GetCode(checksum); err == nil && bytes.Equal(have, code) {
		return nil
	}
	f, err := os.CreateTemp(e.config.CodeDir, "new-*")
	if err != nil {
		return err
	}
	defer os.Remove(f.Name())
	_, err = f.Write(code)
	err = errors.Join(err, f.Sync(), f.Close())
	if err != nil {
		return err
	}
	if err := os.Rename(f.Name(), e.path(checksum)); err != nil {
		return err
	}
	dir, err := os.Open(e.config.CodeDir)
	if err != nil {
		return err
	}
	return errors.Join(dir.Sync(), dir.Close())
}

func checkChecksum(checksum wasmvm.Checksum) error {
	if len(checksum) != wasmvmtypes.ChecksumLen {
		return fmt.Errorf("a checksum has %d bytes, not %d", wasmvmtypes.ChecksumLen, len(checksum))
	}
	return nil
}

// GetCode gives the code as it was stored.
func (e *Engine) GetCode(checksum wasmvm.Checksum) (wasmvm.WasmCode, error) {
	if err := checkChecksum(checksum); err != nil {
		return nil, err
	}
	code, err := os.ReadFile(e.path(checksum))
	if err != nil {
		return nil, fmt.Errorf("no code %s: %w", checksum, err)
	}
	if hash := sha256.Sum256(code); !bytes.Equal(hash[:], checksum) {
		return nil, fmt.Errorf("the file of code %s is damaged", checksum)
	}
	return code, nil
}

// AnalyzeCode gives what the launcher said when it got the code. After a restart it gets the code once more for that.
func (e *Engine) AnalyzeCode(checksum wasmvm.Checksum) (*wasmvmtypes.AnalysisReport, error) {
	if err := checkChecksum(checksum); err != nil {
		return nil, err
	}
	find := func() (*wasmvmtypes.AnalysisReport, bool) {
		e.lock.Lock()
		defer e.lock.Unlock()
		r, ok := e.reports[[32]byte(checksum)]
		if !ok {
			return nil, false
		}
		r.Entrypoints = slices.Clone(r.Entrypoints)
		if r.ContractMigrateVersion != nil {
			n := *r.ContractMigrateVersion
			r.ContractMigrateVersion = &n
		}
		return &r, true
	}
	if r, ok := find(); ok {
		return r, nil
	}
	if err := e.restore(checksum); err != nil {
		// wasmd only asks for code that the chain has.
		e.fail(err, true)
	}
	r, _ := find()
	return r, nil
}

// restore gives the launcher the code from CodeDir, for example after its cache was removed.
func (e *Engine) restore(checksum wasmvm.Checksum) error {
	code, err := e.GetCode(checksum)
	if err != nil {
		return err
	}
	_, err = e.put(code, false)
	return err
}

// Pin only checks that the code is there. The launcher keeps programs on disk and the last ones waiting, whether pinned or not.
// wasmd only pins code that the chain has, so it is a fault if it isn't there.
func (e *Engine) Pin(checksum wasmvm.Checksum) error {
	if err := checkChecksum(checksum); err != nil {
		return err
	}
	if _, err := e.GetCode(checksum); err != nil {
		e.fail(err, true)
	}
	return nil
}

// Unpin does nothing, as Pin keeps nothing.
func (e *Engine) Unpin(checksum wasmvm.Checksum) error { return checkChecksum(checksum) }

// SyncPinnedCodes is Pin for each of them.
func (e *Engine) SyncPinnedCodes(checksums []wasmvm.Checksum) error {
	for _, c := range checksums {
		if err := e.Pin(c); err != nil {
			return err
		}
	}
	return nil
}

// GetMetrics isn't supported, as the launcher's protocol has no numbers of its cache.
func (e *Engine) GetMetrics() (*wasmvmtypes.Metrics, error) {
	return nil, fmt.Errorf("GetMetrics: %w", ErrUnsupported)
}

// GetPinnedMetrics isn't supported, as nothing is pinned.
func (e *Engine) GetPinnedMetrics() (*wasmvmtypes.PinnedMetrics, error) {
	return nil, fmt.Errorf("GetPinnedMetrics: %w", ErrUnsupported)
}
