shader_type spatial;
render_mode cull_back, diffuse_burley, specular_schlick_ggx;

uniform vec4 albedo_color : source_color = vec4(0.72, 0.71, 0.68, 1.0);
uniform float roughness : hint_range(0.0, 1.0) = 0.72;
uniform float metallic : hint_range(0.0, 1.0) = 0.0;
// Independent vertical viewmodel FOV (50 deg vertical ~= 78 deg horizontal on 16:9)
// while keeping the world Camera3D at 103 deg.
uniform float viewmodel_vfov : hint_range(30.0, 85.0) = 50.0;

void vertex() {
	float current_y = abs(PROJECTION_MATRIX[1][1]);
	float target_y = 1.0 / tan(radians(viewmodel_vfov) * 0.5);
	float ratio = target_y / max(current_y, 0.0001);
	PROJECTION_MATRIX[0][0] *= ratio;
	PROJECTION_MATRIX[1][1] *= ratio;
}

void fragment() {
	ALBEDO = albedo_color.rgb;
	ROUGHNESS = roughness;
	METALLIC = metallic;
}
