//go:build cgo

package engine

import (
	"context"
	"encoding/base64"
	"encoding/binary"
	"encoding/json"
	"testing"

	"github.com/stretchr/testify/require"

	sdk "github.com/cosmos/cosmos-sdk/types"

	"github.com/CosmWasm/wasmd/x/wasm/keeper"
)

const askerValue = `{"ok":"e30="}`

// asker is a contract, written by hand, that changes its storage and then has the chain query its own contract:
//
//	execute: k = askerValue; r = query_chain(message)
//	sudo:    remove k;       r = query_chain(message)
//	query:   gives k
func asker() []byte {
	leb := func(n int) (b []byte) {
		for ; n >= 0x80; n >>= 7 {
			b = append(b, byte(n)|0x80)
		}
		return append(b, byte(n))
	}
	vec := func(items ...[]byte) []byte {
		b := leb(len(items))
		for _, i := range items {
			b = append(b, i...)
		}
		return b
	}
	sized := func(b []byte) []byte { return append(leb(len(b)), b...) }
	name := func(s string) []byte { return sized([]byte(s)) }
	join := func(all ...[]byte) (b []byte) {
		for _, a := range all {
			b = append(b, a...)
		}
		return b
	}
	section := func(id byte, b []byte) []byte { return join([]byte{id}, sized(b)) }
	kind := func(in, out int) []byte {
		b := join([]byte{0x60}, leb(in))
		for range in {
			b = append(b, 0x7f)
		}
		b = append(b, byte(out))
		for range out {
			b = append(b, 0x7f)
		}
		return b
	}
	imported := func(s string, t byte) []byte { return join(name("env"), name(s), []byte{0, t}) }
	exported := func(s string, what, i byte) []byte { return join(name(s), []byte{what, i}) }
	body := func(code ...byte) []byte { return sized(join([]byte{0}, code, []byte{0x0b})) }
	const (
		get, call, num  = 0x20, 0x10, 0x41
		write, remove   = 0, 1
		ask, read       = 2, 3
		k, v, r, answer = 16, 28, 40, 52 // the regions
	)
	// A region has its offset, capacity and length.
	regions := []byte{}
	for _, x := range [][2]int{{64, 1}, {80, len(askerValue)}, {65, 1}, {100, 9}} {
		for _, w := range []int{x[0], x[1], x[1]} {
			regions = binary.LittleEndian.AppendUint32(regions, uint32(w))
		}
	}
	data := func(at byte, b []byte) []byte { return join([]byte{0, num}, leb(int(at)), []byte{0x0b}, sized(b)) }
	return join([]byte("\x00asm\x01\x00\x00\x00"),
		section(1, vec(kind(2, 0), kind(1, 0), kind(1, 1), kind(0, 0), kind(3, 1), kind(2, 1))),
		section(2, vec(imported("db_write", 0), imported("db_remove", 1), imported("query_chain", 2), imported("db_read", 2))),
		section(3, vec([]byte{3}, []byte{2}, []byte{1}, []byte{4}, []byte{4}, []byte{5}, []byte{5})),
		section(5, vec([]byte{0, 1})),
		section(6, vec([]byte{0x7f, 1, num, 0x80, 0x08, 0x0b})), // the next free byte, from 1024
		section(7, vec(exported("memory", 2, 0), exported("interface_version_8", 0, 4), exported("allocate", 0, 5), exported("deallocate", 0, 6),
			exported("instantiate", 0, 7), exported("execute", 0, 8), exported("query", 0, 9), exported("sudo", 0, 10))),
		section(10, vec(
			body(),
			// allocate: the region is right before its bytes.
			sized(join([]byte{1, 1, 0x7f}, []byte{
				0x23, 0, 0x21, 1, // p = free
				get, 1, get, 1, num, 12, 0x6a, 0x36, 2, 0, // p.offset = p + 12
				get, 1, get, 0, 0x36, 2, 4, // p.capacity = n
				get, 1, num, 0, 0x36, 2, 8, // p.length = 0
				get, 1, num, 12, 0x6a, get, 0, 0x6a, num, 3, 0x6a, num, 0x7c, 0x71, 0x24, 0, // free = (p + 12 + n + 3) & -4
				get, 1, 0x0b,
			})),
			body(),
			body(num, answer),
			body(num, k, num, v, call, write, num, r, get, 2, call, ask, call, write, num, answer),
			body(num, k, call, read),
			body(num, k, call, remove, num, r, get, 1, call, ask, call, write, num, answer),
		)),
		section(11, vec(data(16, regions), join([]byte{0, num}, []byte{0xc0, 0}, []byte{0x0b}, sized([]byte("kr"))),
			join([]byte{0, num}, []byte{0xd0, 0}, []byte{0x0b}, sized([]byte(askerValue))),
			join([]byte{0, num}, []byte{0xe4, 0}, []byte{0x0b}, sized([]byte(`{"ok":{}}`))))),
	)
}

// The chain sees what a contract has written before its query, and what it has removed.
func TestKeeperSeesWrites(t *testing.T) {
	p := newPair(t)
	one := p.create(p.upload(asker()), `{}`)
	b64 := base64.StdEncoding.EncodeToString
	raw := `{"wasm":{"raw":{"contract_addr":"` + one.String() + `","key":"` + b64([]byte("k")) + `"}}}`
	smart := `{"wasm":{"smart":{"contract_addr":"` + one.String() + `","msg":"e30="}}}`
	said := func() string {
		s := p.sides[0]
		return string(s.k.WasmKeeper.QueryRaw(context.Context(s.ctx), one, []byte("r")))
	}
	remove := func(msg string) after {
		return p.step("sudo "+msg, func(ctx sdk.Context, k keeper.TestKeepers) (any, error) {
			return k.WasmKeeper.Sudo(ctx, one, []byte(msg))
		})
	}
	value, err := json.Marshal([]byte(askerValue))
	require.NoError(t, err)

	require.Empty(t, p.execute(one, raw).err)
	require.Equal(t, `{"ok":{"ok":`+string(value)+`}}`, said())
	require.Empty(t, remove(raw).err)
	require.Equal(t, `{"ok":{"ok":""}}`, said())
	require.Empty(t, p.execute(one, smart).err)
	require.Equal(t, `{"ok":{"ok":"e30="}}`, said())
	require.Empty(t, remove(smart).err)
	require.Contains(t, said(), `{"ok":{"error":`)
	p.done("queries after writes")
}
