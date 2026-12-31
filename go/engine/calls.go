package engine

import (
	"encoding/json"

	wasmvm "github.com/CosmWasm/wasmvm/v2"
	wasmvmtypes "github.com/CosmWasm/wasmvm/v2/types"
)

// The entry points, with their numbers in the launcher's protocol. The store and the gas meter that wasmd passes aren't used, see open.

const (
	entryInstantiate = iota
	entryExecute
	entryMigrate
	entrySudo
	entryReply
	entryQuery
	entryIBCChannelOpen
	entryIBCChannelConnect
	entryIBCChannelClose
	entryIBCPacketReceive
	entryIBCPacketAck
	entryIBCPacketTimeout
	entryIBCSourceCallback
	entryIBCDestinationCallback
)

func result[T any](used uint64, err error, response *T) (*T, uint64, error) {
	if err != nil {
		return nil, used, err
	}
	return response, used, nil
}

// Instantiate calls instantiate.
func (e *Engine) Instantiate(checksum wasmvm.Checksum, env wasmvmtypes.Env, info wasmvmtypes.MessageInfo, msg []byte, _ wasmvm.KVStore, goapi wasmvm.GoAPI,
	querier wasmvm.Querier, _ wasmvm.GasMeter, gasLimit uint64, deserCost wasmvmtypes.UFraction,
) (*wasmvmtypes.ContractResult, uint64, error) {
	infoBin, err := json.Marshal(info)
	if err != nil {
		return nil, 0, err
	}
	var response wasmvmtypes.ContractResult
	used, err := e.run(entryInstantiate, checksum, env, [][]byte{infoBin, msg}, goapi, querier, gasLimit, deserCost, &response)
	return result(used, err, &response)
}

// Execute calls execute.
func (e *Engine) Execute(checksum wasmvm.Checksum, env wasmvmtypes.Env, info wasmvmtypes.MessageInfo, msg []byte, _ wasmvm.KVStore, goapi wasmvm.GoAPI,
	querier wasmvm.Querier, _ wasmvm.GasMeter, gasLimit uint64, deserCost wasmvmtypes.UFraction,
) (*wasmvmtypes.ContractResult, uint64, error) {
	infoBin, err := json.Marshal(info)
	if err != nil {
		return nil, 0, err
	}
	var response wasmvmtypes.ContractResult
	used, err := e.run(entryExecute, checksum, env, [][]byte{infoBin, msg}, goapi, querier, gasLimit, deserCost, &response)
	return result(used, err, &response)
}

// Query calls query, which can't write.
func (e *Engine) Query(checksum wasmvm.Checksum, env wasmvmtypes.Env, msg []byte, _ wasmvm.KVStore, goapi wasmvm.GoAPI,
	querier wasmvm.Querier, _ wasmvm.GasMeter, gasLimit uint64, deserCost wasmvmtypes.UFraction,
) (*wasmvmtypes.QueryResult, uint64, error) {
	var response wasmvmtypes.QueryResult
	used, err := e.run(entryQuery, checksum, env, [][]byte{msg}, goapi, querier, gasLimit, deserCost, &response)
	return result(used, err, &response)
}

// Migrate calls migrate.
func (e *Engine) Migrate(checksum wasmvm.Checksum, env wasmvmtypes.Env, msg []byte, _ wasmvm.KVStore, goapi wasmvm.GoAPI,
	querier wasmvm.Querier, _ wasmvm.GasMeter, gasLimit uint64, deserCost wasmvmtypes.UFraction,
) (*wasmvmtypes.ContractResult, uint64, error) {
	var response wasmvmtypes.ContractResult
	used, err := e.run(entryMigrate, checksum, env, [][]byte{msg}, goapi, querier, gasLimit, deserCost, &response)
	return result(used, err, &response)
}

// MigrateWithInfo calls migrate, and gives it the info if it takes that.
func (e *Engine) MigrateWithInfo(checksum wasmvm.Checksum, env wasmvmtypes.Env, msg []byte, info wasmvmtypes.MigrateInfo, _ wasmvm.KVStore, goapi wasmvm.GoAPI,
	querier wasmvm.Querier, _ wasmvm.GasMeter, gasLimit uint64, deserCost wasmvmtypes.UFraction,
) (*wasmvmtypes.ContractResult, uint64, error) {
	infoBin, err := json.Marshal(info)
	if err != nil {
		return nil, 0, err
	}
	var response wasmvmtypes.ContractResult
	used, err := e.run(entryMigrate, checksum, env, [][]byte{msg, infoBin}, goapi, querier, gasLimit, deserCost, &response)
	return result(used, err, &response)
}

// Sudo calls sudo.
func (e *Engine) Sudo(checksum wasmvm.Checksum, env wasmvmtypes.Env, msg []byte, _ wasmvm.KVStore, goapi wasmvm.GoAPI,
	querier wasmvm.Querier, _ wasmvm.GasMeter, gasLimit uint64, deserCost wasmvmtypes.UFraction,
) (*wasmvmtypes.ContractResult, uint64, error) {
	var response wasmvmtypes.ContractResult
	used, err := e.run(entrySudo, checksum, env, [][]byte{msg}, goapi, querier, gasLimit, deserCost, &response)
	return result(used, err, &response)
}

// Reply calls reply.
func (e *Engine) Reply(checksum wasmvm.Checksum, env wasmvmtypes.Env, reply wasmvmtypes.Reply, _ wasmvm.KVStore, goapi wasmvm.GoAPI,
	querier wasmvm.Querier, _ wasmvm.GasMeter, gasLimit uint64, deserCost wasmvmtypes.UFraction,
) (*wasmvmtypes.ContractResult, uint64, error) {
	replyBin, err := json.Marshal(reply)
	if err != nil {
		return nil, 0, err
	}
	var response wasmvmtypes.ContractResult
	used, err := e.run(entryReply, checksum, env, [][]byte{replyBin}, goapi, querier, gasLimit, deserCost, &response)
	return result(used, err, &response)
}

// IBCChannelOpen calls ibc_channel_open.
func (e *Engine) IBCChannelOpen(checksum wasmvm.Checksum, env wasmvmtypes.Env, msg wasmvmtypes.IBCChannelOpenMsg, _ wasmvm.KVStore, goapi wasmvm.GoAPI,
	querier wasmvm.Querier, _ wasmvm.GasMeter, gasLimit uint64, deserCost wasmvmtypes.UFraction,
) (*wasmvmtypes.IBCChannelOpenResult, uint64, error) {
	msgBin, err := json.Marshal(msg)
	if err != nil {
		return nil, 0, err
	}
	var response wasmvmtypes.IBCChannelOpenResult
	used, err := e.run(entryIBCChannelOpen, checksum, env, [][]byte{msgBin}, goapi, querier, gasLimit, deserCost, &response)
	return result(used, err, &response)
}

// IBCChannelConnect calls ibc_channel_connect.
func (e *Engine) IBCChannelConnect(checksum wasmvm.Checksum, env wasmvmtypes.Env, msg wasmvmtypes.IBCChannelConnectMsg, _ wasmvm.KVStore, goapi wasmvm.GoAPI,
	querier wasmvm.Querier, _ wasmvm.GasMeter, gasLimit uint64, deserCost wasmvmtypes.UFraction,
) (*wasmvmtypes.IBCBasicResult, uint64, error) {
	msgBin, err := json.Marshal(msg)
	if err != nil {
		return nil, 0, err
	}
	var response wasmvmtypes.IBCBasicResult
	used, err := e.run(entryIBCChannelConnect, checksum, env, [][]byte{msgBin}, goapi, querier, gasLimit, deserCost, &response)
	return result(used, err, &response)
}

// IBCChannelClose calls ibc_channel_close.
func (e *Engine) IBCChannelClose(checksum wasmvm.Checksum, env wasmvmtypes.Env, msg wasmvmtypes.IBCChannelCloseMsg, _ wasmvm.KVStore, goapi wasmvm.GoAPI,
	querier wasmvm.Querier, _ wasmvm.GasMeter, gasLimit uint64, deserCost wasmvmtypes.UFraction,
) (*wasmvmtypes.IBCBasicResult, uint64, error) {
	msgBin, err := json.Marshal(msg)
	if err != nil {
		return nil, 0, err
	}
	var response wasmvmtypes.IBCBasicResult
	used, err := e.run(entryIBCChannelClose, checksum, env, [][]byte{msgBin}, goapi, querier, gasLimit, deserCost, &response)
	return result(used, err, &response)
}

// IBCPacketReceive calls ibc_packet_receive.
func (e *Engine) IBCPacketReceive(checksum wasmvm.Checksum, env wasmvmtypes.Env, msg wasmvmtypes.IBCPacketReceiveMsg, _ wasmvm.KVStore, goapi wasmvm.GoAPI,
	querier wasmvm.Querier, _ wasmvm.GasMeter, gasLimit uint64, deserCost wasmvmtypes.UFraction,
) (*wasmvmtypes.IBCReceiveResult, uint64, error) {
	msgBin, err := json.Marshal(msg)
	if err != nil {
		return nil, 0, err
	}
	var response wasmvmtypes.IBCReceiveResult
	used, err := e.run(entryIBCPacketReceive, checksum, env, [][]byte{msgBin}, goapi, querier, gasLimit, deserCost, &response)
	return result(used, err, &response)
}

// IBCPacketAck calls ibc_packet_ack.
func (e *Engine) IBCPacketAck(checksum wasmvm.Checksum, env wasmvmtypes.Env, msg wasmvmtypes.IBCPacketAckMsg, _ wasmvm.KVStore, goapi wasmvm.GoAPI,
	querier wasmvm.Querier, _ wasmvm.GasMeter, gasLimit uint64, deserCost wasmvmtypes.UFraction,
) (*wasmvmtypes.IBCBasicResult, uint64, error) {
	msgBin, err := json.Marshal(msg)
	if err != nil {
		return nil, 0, err
	}
	var response wasmvmtypes.IBCBasicResult
	used, err := e.run(entryIBCPacketAck, checksum, env, [][]byte{msgBin}, goapi, querier, gasLimit, deserCost, &response)
	return result(used, err, &response)
}

// IBCPacketTimeout calls ibc_packet_timeout.
func (e *Engine) IBCPacketTimeout(checksum wasmvm.Checksum, env wasmvmtypes.Env, msg wasmvmtypes.IBCPacketTimeoutMsg, _ wasmvm.KVStore, goapi wasmvm.GoAPI,
	querier wasmvm.Querier, _ wasmvm.GasMeter, gasLimit uint64, deserCost wasmvmtypes.UFraction,
) (*wasmvmtypes.IBCBasicResult, uint64, error) {
	msgBin, err := json.Marshal(msg)
	if err != nil {
		return nil, 0, err
	}
	var response wasmvmtypes.IBCBasicResult
	used, err := e.run(entryIBCPacketTimeout, checksum, env, [][]byte{msgBin}, goapi, querier, gasLimit, deserCost, &response)
	return result(used, err, &response)
}

// IBCSourceCallback calls ibc_source_callback.
func (e *Engine) IBCSourceCallback(checksum wasmvm.Checksum, env wasmvmtypes.Env, msg wasmvmtypes.IBCSourceCallbackMsg, _ wasmvm.KVStore, goapi wasmvm.GoAPI,
	querier wasmvm.Querier, _ wasmvm.GasMeter, gasLimit uint64, deserCost wasmvmtypes.UFraction,
) (*wasmvmtypes.IBCBasicResult, uint64, error) {
	msgBin, err := json.Marshal(msg)
	if err != nil {
		return nil, 0, err
	}
	var response wasmvmtypes.IBCBasicResult
	used, err := e.run(entryIBCSourceCallback, checksum, env, [][]byte{msgBin}, goapi, querier, gasLimit, deserCost, &response)
	return result(used, err, &response)
}

// IBCDestinationCallback calls ibc_destination_callback.
func (e *Engine) IBCDestinationCallback(checksum wasmvm.Checksum, env wasmvmtypes.Env, msg wasmvmtypes.IBCDestinationCallbackMsg, _ wasmvm.KVStore, goapi wasmvm.GoAPI,
	querier wasmvm.Querier, _ wasmvm.GasMeter, gasLimit uint64, deserCost wasmvmtypes.UFraction,
) (*wasmvmtypes.IBCBasicResult, uint64, error) {
	msgBin, err := json.Marshal(msg)
	if err != nil {
		return nil, 0, err
	}
	var response wasmvmtypes.IBCBasicResult
	used, err := e.run(entryIBCDestinationCallback, checksum, env, [][]byte{msgBin}, goapi, querier, gasLimit, deserCost, &response)
	return result(used, err, &response)
}
