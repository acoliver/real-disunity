# Camera canvas rectangle matrix

`disunity_ui_camera_rect_matrix` reports a rectangle's native layout matrix in
column-major order for the current viewport. The zero matrix indicates there is
no active camera canvas layout for the object. The query does not drive the
hierarchy transforms that scripts use when building meshes.
