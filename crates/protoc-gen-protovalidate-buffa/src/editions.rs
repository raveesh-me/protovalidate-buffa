//! Which edition a file is, including editions newer than the bundled
//! `descriptor.proto` knows.

use buffa_codegen::generated::descriptor::FileDescriptorProto;

/// `google.protobuf.Edition.EDITION_2026`.
pub const EDITION_2026: i32 = 1002;

/// The newest edition this plugin generates for.
pub const MAXIMUM_EDITION: i32 = EDITION_2026;

/// `FileDescriptorProto.edition`'s field number.
const FILE_EDITION_FIELD: u32 = 14;

/// The file's edition as a `google.protobuf.Edition` number, or `None` for
/// a proto2 or proto3 file.
#[must_use]
pub fn file_edition(file: &FileDescriptorProto) -> Option<i32> {
    file.edition
        .map(|e| e as i32)
        .or_else(|| edition_from_unknown_fields(file))
}

/// Whether the file uses editions syntax (of any edition).
#[must_use]
pub fn is_editions_file(file: &FileDescriptorProto) -> bool {
    file_edition(file).is_some()
}

/// The raw edition number in the descriptor's unknown fields.
///
/// WORKAROUND: buffa's bundled `descriptor.proto` stops at EDITION_2024, so
/// an edition-2026 file decodes with `edition: None` and the value lands in
/// the unknown fields. The test `buffa_still_needs_the_edition_2026_workaround`
/// fails once buffa decodes 2026 itself; then delete this function.
#[must_use]
pub fn edition_from_unknown_fields(file: &FileDescriptorProto) -> Option<i32> {
    file.__buffa_unknown_fields.iter().find_map(|u| {
        if u.number != FILE_EDITION_FIELD {
            return None;
        }
        match &u.data {
            buffa::unknown_fields::UnknownFieldData::Varint(v) => i32::try_from(*v).ok(),
            _ => None,
        }
    })
}
