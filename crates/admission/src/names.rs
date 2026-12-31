//! The names that a contract and its chain share: entry points and host functions.

use wasmparser::{FuncType, ValType};

/// An entry point that a chain can call. The codes are 0 to 13 in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[allow(missing_docs)]
pub enum Entry {
    Instantiate,
    Execute,
    Migrate,
    Sudo,
    Reply,
    Query,
    IbcChannelOpen,
    IbcChannelConnect,
    IbcChannelClose,
    IbcPacketReceive,
    IbcPacketAck,
    IbcPacketTimeout,
    IbcSourceCallback,
    IbcDestinationCallback,
}

impl Entry {
    /// All of them, by their codes
    pub const ALL: [Entry; 14] = [
        Entry::Instantiate,
        Entry::Execute,
        Entry::Migrate,
        Entry::Sudo,
        Entry::Reply,
        Entry::Query,
        Entry::IbcChannelOpen,
        Entry::IbcChannelConnect,
        Entry::IbcChannelClose,
        Entry::IbcPacketReceive,
        Entry::IbcPacketAck,
        Entry::IbcPacketTimeout,
        Entry::IbcSourceCallback,
        Entry::IbcDestinationCallback,
    ];

    /// The six that make a contract an IBC contract
    pub const IBC: [Entry; 6] = [
        Entry::IbcChannelOpen,
        Entry::IbcChannelConnect,
        Entry::IbcChannelClose,
        Entry::IbcPacketReceive,
        Entry::IbcPacketAck,
        Entry::IbcPacketTimeout,
    ];

    /// The number that stands for it in messages
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// The name of the export
    pub const fn name(self) -> &'static str {
        match self {
            Entry::Instantiate => "instantiate",
            Entry::Execute => "execute",
            Entry::Migrate => "migrate",
            Entry::Sudo => "sudo",
            Entry::Reply => "reply",
            Entry::Query => "query",
            Entry::IbcChannelOpen => "ibc_channel_open",
            Entry::IbcChannelConnect => "ibc_channel_connect",
            Entry::IbcChannelClose => "ibc_channel_close",
            Entry::IbcPacketReceive => "ibc_packet_receive",
            Entry::IbcPacketAck => "ibc_packet_ack",
            Entry::IbcPacketTimeout => "ibc_packet_timeout",
            Entry::IbcSourceCallback => "ibc_source_callback",
            Entry::IbcDestinationCallback => "ibc_destination_callback",
        }
    }
}

/// A host function that checks signatures. The codes are 1 to 11, as in `cw-signatures`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[allow(missing_docs)]
pub enum Function {
    Secp256k1Verify = 1,
    Secp256k1RecoverPubkey,
    Secp256r1Verify,
    Secp256r1RecoverPubkey,
    Ed25519Verify,
    Ed25519BatchVerify,
    Bls12381AggregateG1,
    Bls12381AggregateG2,
    Bls12381PairingEquality,
    Bls12381HashToG1,
    Bls12381HashToG2,
}

impl Function {
    /// All of them, by their codes
    pub const ALL: [Function; 11] = [
        Function::Secp256k1Verify,
        Function::Secp256k1RecoverPubkey,
        Function::Secp256r1Verify,
        Function::Secp256r1RecoverPubkey,
        Function::Ed25519Verify,
        Function::Ed25519BatchVerify,
        Function::Bls12381AggregateG1,
        Function::Bls12381AggregateG2,
        Function::Bls12381PairingEquality,
        Function::Bls12381HashToG1,
        Function::Bls12381HashToG2,
    ];

    /// The number that the shim puts into the first argument
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// The name of the import, in `env`
    pub const fn name(self) -> &'static str {
        match self {
            Function::Secp256k1Verify => "secp256k1_verify",
            Function::Secp256k1RecoverPubkey => "secp256k1_recover_pubkey",
            Function::Secp256r1Verify => "secp256r1_verify",
            Function::Secp256r1RecoverPubkey => "secp256r1_recover_pubkey",
            Function::Ed25519Verify => "ed25519_verify",
            Function::Ed25519BatchVerify => "ed25519_batch_verify",
            Function::Bls12381AggregateG1 => "bls12_381_aggregate_g1",
            Function::Bls12381AggregateG2 => "bls12_381_aggregate_g2",
            Function::Bls12381PairingEquality => "bls12_381_pairing_equality",
            Function::Bls12381HashToG1 => "bls12_381_hash_to_g1",
            Function::Bls12381HashToG2 => "bls12_381_hash_to_g2",
        }
    }

    pub(crate) fn of(module: &str, name: &str) -> Option<Function> {
        if module != "env" {
            return None;
        }
        Self::ALL.into_iter().find(|f| f.name() == name)
    }
}

/// The 24 imports of cosmwasm-vm 2.3.7 (`compatibility.rs:16`), all in `env`, with how many i32 each takes and what it gives (`imports.rs`).
const IMPORTS: [(&str, usize, Option<ValType>); 24] = [
    ("abort", 1, None),
    ("db_read", 1, Some(ValType::I32)),
    ("db_write", 2, None),
    ("db_remove", 1, None),
    ("addr_validate", 1, Some(ValType::I32)),
    ("addr_canonicalize", 2, Some(ValType::I32)),
    ("addr_humanize", 2, Some(ValType::I32)),
    ("bls12_381_aggregate_g1", 2, Some(ValType::I32)),
    ("bls12_381_aggregate_g2", 2, Some(ValType::I32)),
    ("bls12_381_pairing_equality", 4, Some(ValType::I32)),
    ("bls12_381_hash_to_g1", 4, Some(ValType::I32)),
    ("bls12_381_hash_to_g2", 4, Some(ValType::I32)),
    ("secp256k1_verify", 3, Some(ValType::I32)),
    ("secp256k1_recover_pubkey", 3, Some(ValType::I64)),
    ("secp256r1_verify", 3, Some(ValType::I32)),
    ("secp256r1_recover_pubkey", 3, Some(ValType::I64)),
    ("ed25519_verify", 3, Some(ValType::I32)),
    ("ed25519_batch_verify", 3, Some(ValType::I32)),
    ("debug", 1, None),
    ("query_chain", 1, Some(ValType::I32)),
    ("db_scan", 3, Some(ValType::I32)),
    ("db_next", 1, Some(ValType::I32)),
    ("db_next_key", 1, Some(ValType::I32)),
    ("db_next_value", 1, Some(ValType::I32)),
];

/// Whether cosmwasm-vm has this import. Like there, the two names are joined first.
pub(crate) fn is_import(full_name: &str) -> bool {
    IMPORTS
        .iter()
        .any(|(name, _, _)| full_name.strip_prefix("env.") == Some(name))
}

/// Whether cosmwasm-vm's function of this name has this type
pub(crate) fn has_type(module: &str, name: &str, ty: &FuncType) -> bool {
    module == "env"
        && IMPORTS.iter().any(|(n, params, result)| {
            *n == name
                && ty.params().len() == *params
                && ty.params().iter().all(|p| *p == ValType::I32)
                && ty.results() == result.as_slice()
        })
}
