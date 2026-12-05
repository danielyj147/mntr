mod attribute;
mod attribute_list;
mod build;
mod edit;
pub(crate) mod record;
mod reference;
mod standard_information;

pub use attribute::{Attribute, AttributeType, NonResident};
pub use attribute_list::{AttributeListEntry, parse_attribute_list};
pub use build::{Extent, non_resident_attribute, resident_attribute};
pub use edit::Slot;
pub use record::{FileRecord, RecordFlags};
pub use reference::{FileReference, well_known};
pub use standard_information::{FileAttributes, StandardInformation, nt_time_to_unix};
