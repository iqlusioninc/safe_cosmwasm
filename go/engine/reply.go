package engine

import (
	"encoding/binary"
	"encoding/json"
	"fmt"

	wasmvmtypes "github.com/CosmWasm/wasmvm/v2/types"
)

type hasSubMessages interface{ SubMessages() []wasmvmtypes.SubMsg }

// deserialize is wasmvm's DeserializeResponse, which it only has with cgo.
func deserialize(gasLimit uint64, deserCost wasmvmtypes.UFraction, report *wasmvmtypes.GasReport, data []byte, response any) error {
	price := deserCost.Mul(uint64(len(data))).Floor()
	if gasLimit < price+report.UsedInternally {
		return fmt.Errorf("Insufficient gas left to deserialize contract execution result (%d bytes)", len(data)) //nolint:staticcheck // wasmvm's words
	}
	report.UsedInternally += price
	report.Remaining -= price
	if err := json.Unmarshal(data, response); err != nil {
		return err
	}
	const mostPayload = 128 * 1024
	if r, ok := response.(hasSubMessages); ok {
		for i, m := range r.SubMessages() {
			if len(m.Payload) > mostPayload {
				return fmt.Errorf("reply contains submessage at index %d with payload larger than %d bytes: %d bytes", i, mostPayload, len(m.Payload))
			}
		}
	}
	return nil
}

// last is the storage access at which the gas ran out: what the chain had charged before it, the gas left then, and the pieces of its
// price in the order in which the SDK charges them. A launcher that doesn't say this leaves the text empty.
type last struct {
	external, left uint64
	pieces         []uint64
}

func readLast(text []byte) (last, bool) {
	if len(text) < 16 || len(text)%8 != 0 {
		return last{}, false
	}
	var all []uint64
	for i := 0; i < len(text); i += 8 {
		all = append(all, binary.LittleEndian.Uint64(text[i:]))
	}
	return last{external: all[0], left: all[1], pieces: all[2:]}, true
}

// over tells whether the chain's own meter ran out within the access, and how much of the price it had taken then.
func (l last) over(limit uint64) (uint64, bool) {
	taken := uint64(0)
	for _, p := range l.pieces {
		taken += p
		if l.external+taken > limit {
			return taken, true
		}
	}
	return 0, false
}
