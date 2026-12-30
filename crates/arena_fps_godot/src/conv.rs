use arena_fps_core::Vec3;
use godot::builtin::Vector3;

#[inline]
pub fn to_core(v: Vector3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

#[inline]
pub fn to_godot(v: Vec3) -> Vector3 {
    Vector3::new(v.x, v.y, v.z)
}
