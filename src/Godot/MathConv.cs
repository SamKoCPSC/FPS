using Godot;
using NumVec3 = System.Numerics.Vector3;

namespace ArenaFps.GodotGame;

public static class MathConv
{
    public static NumVec3 ToNumerics(this Vector3 v) => new(v.X, v.Y, v.Z);
    public static Vector3 ToGodot(this NumVec3 v) => new(v.X, v.Y, v.Z);
}
