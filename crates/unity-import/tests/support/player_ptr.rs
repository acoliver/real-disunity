use worldrunner_unity_serialized::object::PPtr;

pub fn ptr(file_id: i32, path_id: i64) -> PPtr {
    PPtr { file_id, path_id }
}
