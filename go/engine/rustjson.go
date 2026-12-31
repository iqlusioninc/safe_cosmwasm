package engine

import (
	"bytes"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"strconv"
	"unicode/utf8"

	wasmvmtypes "github.com/CosmWasm/wasmvm/v2/types"
)

// rustJSON gives the answer to a query as the contract gets it from cosmwasm-vm. There Rust reads Go's JSON and writes it anew, and the
// two don't escape alike. The contract pays for each byte.
func rustJSON(r wasmvmtypes.QuerierResult) []byte {
	if r.Err == nil {
		if len(r.Ok.Err) != 0 && len(r.Ok.Ok) == 0 {
			return wrap("ok", object("error", r.Ok.Err))
		}
		return wrap("ok", object("ok", base64.StdEncoding.EncodeToString(r.Ok.Ok)))
	}
	switch e := r.Err; {
	case e.InvalidRequest != nil:
		return wrap("error", wrap("invalid_request", object("error", e.InvalidRequest.Err, "request", base64.StdEncoding.EncodeToString(e.InvalidRequest.Request))))
	case e.InvalidResponse != nil:
		return wrap("error", wrap("invalid_response", object("error", e.InvalidResponse.Err, "response", base64.StdEncoding.EncodeToString(e.InvalidResponse.Response))))
	case e.NoSuchContract != nil:
		if e.NoSuchContract.Addr == "" {
			return missing(r, "addr")
		}
		return wrap("error", wrap("no_such_contract", object("addr", e.NoSuchContract.Addr)))
	case e.NoSuchCode != nil:
		if e.NoSuchCode.CodeID == 0 {
			return missing(r, "code_id")
		}
		return wrap("error", wrap("no_such_code", []byte(`{"code_id":`+strconv.FormatUint(e.NoSuchCode.CodeID, 10)+`}`)))
	case e.UnsupportedRequest != nil:
		if e.UnsupportedRequest.Kind == "" {
			return missing(r, "kind")
		}
		return wrap("error", wrap("unsupported_request", object("kind", e.UnsupportedRequest.Kind)))
	}
	return wrap("error", []byte(`{"unknown":{}}`))
}

// missing is for an empty field, which Go leaves out and Rust then misses.
func missing(r wasmvmtypes.QuerierResult, field string) []byte {
	sent, _ := json.Marshal(r)
	why := fmt.Sprintf("Parsing Go response: missing field `%s` at line 1 column %d", field, bytes.Index(sent, []byte("{}"))+2)
	return wrap("error", wrap("invalid_response", object("error", why, "response", base64.StdEncoding.EncodeToString(sent))))
}

func wrap(name string, value []byte) []byte {
	return append(append([]byte(`{"`+name+`":`), value...), '}')
}

func object(pairs ...string) []byte {
	b := []byte{'{'}
	for i := 0; i < len(pairs); i += 2 {
		if i > 0 {
			b = append(b, ',')
		}
		b = append(b, '"')
		b = append(b, pairs[i]...)
		b = append(b, `":`...)
		b = appendString(b, pairs[i+1])
	}
	return append(b, '}')
}

// appendString is serde_json's: only quotes, backslashes and control characters are escaped.
func appendString(b []byte, s string) []byte {
	b = append(b, '"')
	for _, r := range s { // bytes that aren't UTF-8 become U+FFFD, as in encoding/json
		switch r {
		case '"', '\\':
			b = append(b, '\\', byte(r))
		case '\b':
			b = append(b, `\b`...)
		case '\f':
			b = append(b, `\f`...)
		case '\n':
			b = append(b, `\n`...)
		case '\r':
			b = append(b, `\r`...)
		case '\t':
			b = append(b, `\t`...)
		default:
			if r < 0x20 {
				b = append(b, fmt.Sprintf(`\u%04x`, r)...)
			} else {
				b = utf8.AppendRune(b, r)
			}
		}
	}
	return append(b, '"')
}

// userError is the text of an error for the contract, cut as libwasmvm does it (error/go.rs). Rust makes one U+FFFD of a cut character
// where Go would make one of each byte.
func userError(err error) []byte {
	const most = 8 * 1024
	text := []byte(err.Error())
	if len(text) > most {
		text = text[:most]
	}
	return bytes.ToValidUTF8(text, []byte("\uFFFD"))
}
