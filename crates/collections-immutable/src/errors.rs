//! The .NET exception messages the immutable collections share.

use rustnet_system::Exception;

pub(crate) fn index_out_of_range() -> Exception {
    Exception::argument_out_of_range(
        "index",
        "Index was out of range. Must be non-negative and less than the size of the collection.",
    )
}

pub(crate) fn insert_out_of_range() -> Exception {
    Exception::argument_out_of_range("index", "Index must be within the bounds of the List.")
}

pub(crate) fn range_out_of_bounds() -> Exception {
    Exception::argument(
        "count",
        "Offset and length were out of bounds for the array or count is greater than the number of elements from index to the end of the source collection.",
    )
}

pub(crate) fn empty_instance() -> Exception {
    Exception::invalid_operation("This operation does not apply to an empty instance.")
}
