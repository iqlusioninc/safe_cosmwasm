//go:build cgo

package engine

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"sync"
	"testing"
	"time"

	storetypes "cosmossdk.io/store/types"
	"github.com/stretchr/testify/require"

	"github.com/cosmos/cosmos-sdk/types/bech32"

	"github.com/CosmWasm/wasmd/x/wasm/keeper"
	"github.com/CosmWasm/wasmd/x/wasm/types"
	wasmvm "github.com/CosmWasm/wasmvm/v2"
)

// The tests run the same in two engines in this process: libwasmvm, and this package with a real launcher. They need
//
//	CW_LAUNCHER  the launcher with admission and signatures (crates/launcher/joined), and cw-jail beside it
//	CW_TRIAL     a folder with wasmc, host, contracts/ and in/, as for the launcher's own tests
var (
	launcher = os.Getenv("CW_LAUNCHER")
	trial    = os.Getenv("CW_TRIAL")
)

// need skips a test that has nothing to run with. CW_REQUIRE makes that a failure.
func need(t testing.TB) {
	if launcher == "" || trial == "" {
		if os.Getenv("CW_REQUIRE") != "" {
			t.Fatal("CW_LAUNCHER and CW_TRIAL aren't set")
		}
		t.Skip("CW_LAUNCHER and CW_TRIAL aren't set")
	}
}

// daemon is a launcher in a folder of its own. It can be stopped and started again.
type daemon struct {
	dir string
	cmd *exec.Cmd
}

func (d *daemon) socket() string { return filepath.Join(d.dir, "s", "socket") }

func (d *daemon) start() error {
	log, err := os.OpenFile(filepath.Join(d.dir, "log"), os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o600)
	if err != nil {
		return err
	}
	defer log.Close()
	d.cmd = exec.Command(launcher, filepath.Join(d.dir, "settings"), d.socket())
	d.cmd.Stdout, d.cmd.Stderr = log, log
	if err := d.cmd.Start(); err != nil {
		return err
	}
	for range 500 {
		if k, err := dial(d.socket(), time.Minute); err == nil {
			k.close()
			return nil
		}
		time.Sleep(20 * time.Millisecond)
	}
	said, _ := os.ReadFile(filepath.Join(d.dir, "log"))
	return fmt.Errorf("the launcher doesn't answer: %s", said)
}

func (d *daemon) stop() {
	if d.cmd != nil {
		d.cmd.Process.Kill()
		d.cmd.Wait()
		d.cmd = nil
	}
}

func newDaemon(dir, more string) (*daemon, error) {
	d := &daemon{dir: dir}
	if err := os.MkdirAll(filepath.Join(dir, "s"), 0o700); err != nil {
		return nil, err
	}
	settings := fmt.Sprintf("jail = %s\ncache = %s\nat_once = 8\n%s", filepath.Join(filepath.Dir(launcher), "cw-jail"), filepath.Join(dir, "cache"), more)
	for _, name := range []string{"wasmc", "host"} {
		b, err := os.ReadFile(filepath.Join(trial, name))
		if err != nil {
			return nil, err
		}
		settings += fmt.Sprintf("%s = %s\n%s_sha256 = %x\n", name, filepath.Join(trial, name), name, sha256.Sum256(b))
	}
	if err := os.WriteFile(filepath.Join(dir, "settings"), []byte(settings), 0o600); err != nil {
		return nil, err
	}
	return d, d.start()
}

// shared is one launcher and one libwasmvm for all tests.
var shared struct {
	sync.Once
	err error
	dir string
	d   *daemon
	vm  *wasmvm.VM
}

func TestMain(m *testing.M) {
	code := m.Run()
	if shared.d != nil {
		shared.d.stop()
	}
	if shared.dir != "" {
		os.RemoveAll(shared.dir)
	}
	os.Exit(code)
}

func original(t testing.TB) *wasmvm.VM {
	need(t)
	shared.Do(func() {
		// A socket's path has to be short.
		if shared.dir, shared.err = os.MkdirTemp("", "cw"); shared.err != nil {
			return
		}
		if shared.d, shared.err = newDaemon(filepath.Join(shared.dir, "d"), ""); shared.err != nil {
			return
		}
		shared.vm, shared.err = wasmvm.NewVM(filepath.Join(shared.dir, "vm"), keeper.BuiltInCapabilities(), 32, false, 100)
	})
	require.NoError(t, shared.err)
	return shared.vm
}

// compiled is a new engine on the shared launcher.
func compiled(t testing.TB, key func() storetypes.StoreKey) *Engine {
	original(t)
	return onDaemon(t, shared.d, key, func(f *Fault) { t.Logf("fault: %v", f) })
}

func onDaemon(t testing.TB, d *daemon, key func() storetypes.StoreKey, onFault func(*Fault)) *Engine {
	e, err := New(Config{Socket: d.socket(), CodeDir: t.TempDir(), StoreKey: key, OnFault: onFault})
	require.NoError(t, err)
	t.Cleanup(e.Cleanup)
	return e
}

func contract(t testing.TB, name string) []byte {
	need(t)
	found, err := filepath.Glob(filepath.Join(trial, "contracts", name+"*.wasm"))
	require.NoError(t, err)
	require.NotEmpty(t, found, name)
	b, err := os.ReadFile(found[0])
	require.NoError(t, err)
	return b
}

func contracts(t testing.TB) map[string][]byte {
	need(t)
	files, err := filepath.Glob(filepath.Join(trial, "contracts", "*.wasm"))
	require.NoError(t, err)
	all := map[string][]byte{}
	for _, f := range files {
		b, err := os.ReadFile(f)
		require.NoError(t, err)
		all[strings.TrimSuffix(filepath.Base(f), ".wasm")] = b
	}
	require.NotEmpty(t, all)
	return all
}

func unhex(t testing.TB, s string) []byte {
	b, err := hex.DecodeString(s)
	require.NoError(t, err)
	return b
}

var mockAddress = regexp.MustCompile(`cosmwasm1[02-9ac-hj-np-z]{38,58}`)

// here rewrites cosmwasm-vm's mock addresses to this chain's prefix. Those with a wrong checksum stay.
func here(b []byte) []byte {
	return mockAddress.ReplaceAllFunc(b, func(a []byte) []byte {
		_, raw, err := bech32.DecodeAndConvert(string(a))
		if err != nil {
			return a
		}
		s, err := bech32.ConvertAndEncode("cosmos", raw)
		if err != nil {
			return a
		}
		return []byte(s)
	})
}

type entries map[string][]byte

func dump(store storetypes.KVStore) entries {
	all := entries{}
	it := store.Iterator(nil, nil)
	defer it.Close()
	for ; it.Valid(); it.Next() {
		all[string(it.Key())] = it.Value()
	}
	return all
}

func (a entries) equal(b entries) bool {
	if len(a) != len(b) {
		return false
	}
	for k, v := range a {
		if w, ok := b[k]; !ok || !bytes.Equal(v, w) {
			return false
		}
	}
	return true
}

var _ types.WasmEngine = (*wasmvm.VM)(nil)
