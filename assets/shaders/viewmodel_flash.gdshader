shader_type spatial;
render_mode unshaded, blend_add, cull_disabled, depth_draw_never;

uniform vec4 flash_color : source_color = vec4(1.0, 0.80, 0.32, 0.95);
uniform float viewmodel_vfov : hint_range(30.0, 85.0) = 50.0;

void vertex() {
	float current_y = abs(PROJECTION_MATRIX[1][1]);
	float target_y = 1.0 / tan(radians(viewmodel_vfov) * 0.5);
	float ratio = target_y / max(current_y, 0.0001);
	PROJECTION_MATRIX[0][0] *= ratio;
	PROJECTION_MATRIX[1][1] *= ratio;
}

void fragment() {
	ALBEDO = flash_color.rgb;
	ALPHA = flash_color.a;
}
