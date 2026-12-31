package engine

import (
	"errors"
	"fmt"
	"os"

	sdk "github.com/cosmos/cosmos-sdk/types"
)

// ErrUnsupported is what a method gives that the launcher has nothing for. See the README for the list.
var ErrUnsupported = errors.New("not supported by the compiled engine")

// Fault says that this node could not run a contract or store code: the launcher is gone, a process died or hung, or a setting is
// wrong. It says nothing about the message, and other nodes may have run it. So it must never end up in the state as a failed message.
type Fault struct {
	Err error
	// Whether the outcome would have been committed, as far as the context tells. It is false for queries, simulations, CheckTx and
	// proposals.
	Committing bool
}

func (f *Fault) Error() string { return "the compiled engine could not run this: " + f.Err.Error() }
func (f *Fault) Unwrap() error { return f.Err }

// Halt is meant for [Config.OnFault] of a node. It ends the process if the outcome would have been committed. For all else it returns,
// and the query, simulation or check fails.
func Halt(f *Fault) {
	if f.Committing {
		fmt.Fprintf(os.Stderr, "HALT: %v\n", f)
		os.Exit(1)
	}
}

func committing(ctx sdk.Context) bool {
	switch ctx.ExecMode() {
	case sdk.ExecModeSimulate,
		sdk.ExecModeCheck,
		sdk.ExecModeReCheck,
		sdk.ExecModePrepareProposal,
		sdk.ExecModeProcessProposal,
		sdk.ExecModeVoteExtension,
		sdk.ExecModeVerifyVoteExtension:
		return false
	}
	return !ctx.IsCheckTx() && !ctx.IsReCheckTx()
}

// fail reports a fault, and panics if the handler returns. An error would become a failed message in wasmd, or an answer to the
// contract that asked, and a contract can go on after that.
func (e *Engine) fail(err error, committing bool) {
	f := &Fault{Err: err, Committing: committing}
	e.config.OnFault(f)
	panic(f)
}
