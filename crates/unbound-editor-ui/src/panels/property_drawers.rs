//! Typed Unity property drawers for Inspector component & asset fields, Transform cards,
//! Prefab override indicators, reorderable arrays, HDR color/curve/gradient pickers,
//! and the searchable Object Picker modal.

mod arrays;
mod drag_undo;
mod object_picker;
mod primitives;
mod rich_fields;
mod serialized;
#[cfg(test)]
mod tests;
mod transform;
mod values;

#[allow(unused_imports)]
pub(crate) use arrays::reorder_target_index;
pub(crate) use drag_undo::commit_coalesced_pair;
pub use drag_undo::{PropTarget, commit_coalesced_edit, finish_live_drag_if_pointer_up};
pub use object_picker::{
    InspectorDragPayload, ObjectPingRequest, handle_picker_event,
    is_drag_compatible_with_object_field, show_object_picker_modal,
};
pub(crate) use object_picker::{set_frame_drag_payload, take_frame_object_field_events};
pub use serialized::draw_serialized_prop;
pub(crate) use serialized::{
    draw_float_slider_prop, draw_int_slider_prop, draw_serialized_prop_with_label,
};
pub use transform::draw_transform_card;
pub use values::{flags_enum_summary, is_path_overridden, pretty_prop_label};
