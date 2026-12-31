package engine

import (
	"bufio"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net"
	"time"
)

// The frames of the launcher's socket, as crates/launcher/src/protocol.rs has them. Numbers are little-endian.

const (
	version = 2
	maxSize = 128 << 20

	laneConsensus byte = 0
	laneQuery     byte = 1

	tagHello   = 1
	tagStore   = 2
	tagRun     = 3
	tagWelcome = 65
	tagStored  = 66
	tagRefused = 67
	tagOk      = 68
	tagFailed  = 69
	tagFault   = 70
	tagGet     = 80
	tagRange   = 81
	tagQuery   = 82
	tagAddress = 83
	tagValues  = 96
	tagEntries = 97
	tagAnswer  = 98
	tagChecked = 99
)

var errFrame = errors.New("the launcher sent a frame that makes no sense")

// out builds a frame. Its first four bytes are left for the length.
type out struct{ b []byte }

func newFrame(tag byte) *out { return &out{b: []byte{0, 0, 0, 0, tag}} }

func (o *out) u8(x byte)    { o.b = append(o.b, x) }
func (o *out) u32(x uint32) { o.b = binary.LittleEndian.AppendUint32(o.b, x) }
func (o *out) u64(x uint64) { o.b = binary.LittleEndian.AppendUint64(o.b, x) }

// A length that doesn't fit makes the frame too long, and send refuses that.
func (o *out) bytes(b []byte) {
	o.u32(uint32(len(b)))
	o.b = append(o.b, b...)
}

func (o *out) opt(b []byte, there bool) {
	if !there {
		o.u8(0)
		return
	}
	o.u8(1)
	o.bytes(b)
}

// in reads a frame. After the first error everything is empty, and err says so.
type in struct {
	b   []byte
	err error
}

func (i *in) take(n uint64) []byte {
	if i.err != nil || n > uint64(len(i.b)) {
		i.err = errFrame
		return nil
	}
	head := i.b[:n:n]
	i.b = i.b[n:]
	return head
}

func (i *in) u8() byte {
	if b := i.take(1); b != nil {
		return b[0]
	}
	return 0
}

func (i *in) flag() bool {
	x := i.u8()
	if x > 1 {
		i.err = errFrame
	}
	return x == 1
}

func (i *in) u32() uint32 {
	if b := i.take(4); b != nil {
		return binary.LittleEndian.Uint32(b)
	}
	return 0
}

func (i *in) u64() uint64 {
	if b := i.take(8); b != nil {
		return binary.LittleEndian.Uint64(b)
	}
	return 0
}

// bytes is never nil if there was no error, also for no bytes.
func (i *in) bytes() []byte { return i.take(uint64(i.u32())) }

func (i *in) opt() ([]byte, bool) {
	if !i.flag() {
		return nil, false
	}
	return i.bytes(), true
}

func (i *in) list(one func()) {
	for n := i.u32(); n > 0 && i.err == nil; n-- {
		one()
	}
}

func (i *in) blobs() [][]byte {
	var all [][]byte
	i.list(func() { all = append(all, i.bytes()) })
	return all
}

func (i *in) done() error {
	if i.err == nil && len(i.b) != 0 {
		i.err = errFrame
	}
	return i.err
}

// change is what a run did to a key. It was removed if there is no value.
type change struct {
	key, value []byte
	removed    bool
}

func (i *in) changes() []change {
	var all []change
	i.list(func() {
		c := change{key: i.bytes()}
		value, there := i.opt()
		c.value, c.removed = value, !there
		all = append(all, c)
	})
	return all
}

type gasReport struct{ limit, remaining, external, internal uint64 }

func (i *in) report() gasReport {
	return gasReport{limit: i.u64(), remaining: i.u64(), external: i.u64(), internal: i.u64()}
}

// conn is a connection to the launcher. It has one request at a time.
type conn struct {
	c       net.Conn
	r       *bufio.Reader
	silence time.Duration
	engine  [32]byte
}

func dial(socket string, silence time.Duration) (*conn, error) {
	c, err := net.DialTimeout("unix", socket, 10*time.Second)
	if err != nil {
		return nil, err
	}
	k := &conn{c: c, r: bufio.NewReader(c), silence: silence}
	hello := newFrame(tagHello)
	hello.u32(version)
	tag, i, err := k.ask(hello)
	if err != nil {
		c.Close()
		return nil, err
	}
	speaks := i.u32()
	copy(k.engine[:], i.take(32))
	if tag != tagWelcome || i.done() != nil || speaks != version {
		c.Close()
		return nil, errors.New("the launcher speaks another version")
	}
	return k, nil
}

func (k *conn) close() { k.c.Close() }

func (k *conn) send(o *out) error {
	n := len(o.b) - 4
	if n > maxSize {
		return fmt.Errorf("a frame of %d bytes is too long for the launcher", n)
	}
	binary.LittleEndian.PutUint32(o.b, uint32(n))
	if err := k.c.SetDeadline(time.Now().Add(k.silence)); err != nil {
		return err
	}
	_, err := k.c.Write(o.b)
	return err
}

func (k *conn) receive() (byte, *in, error) {
	var head [4]byte
	if _, err := io.ReadFull(k.r, head[:]); err != nil {
		return 0, nil, err
	}
	n := binary.LittleEndian.Uint32(head[:])
	if n == 0 || n > maxSize {
		return 0, nil, errFrame
	}
	b := make([]byte, n)
	if _, err := io.ReadFull(k.r, b); err != nil {
		return 0, nil, err
	}
	return b[0], &in{b: b[1:]}, nil
}

func (k *conn) ask(o *out) (byte, *in, error) {
	if err := k.send(o); err != nil {
		return 0, nil, err
	}
	return k.receive()
}
