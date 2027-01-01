using System.Reflection;
using System.Runtime.InteropServices;
using UnityEngine;
using Disunity.Hosting;

if (ManagedTestCatalog.TryRunArguments(args, early: true))
{
    return;
}

if (args is [var perfLibrary, "rect-dimension-queue" or "rect-matrix"])
{
    DisunityHost.ConfigureNativeLibrary(perfLibrary);
    if (args[1] == "rect-dimension-queue")
    {
        RectDimensionQueueTests.Run();
        RectFlushWorkTests.Run();
    }
    else RectMatrixReadTests.Run();
    return;
}

var assembly = typeof(DisunityHost).Assembly;
Type AbiType(string name) => assembly.GetType($"Disunity.Native.{name}", throwOnError: true)!;
var bindings = AbiType("NativeBindings");
var result = AbiType("DisunityResult");
var command = AbiType("DisunityCommand");
var state = AbiType("DisunityObjectState");
var u32 = typeof(uint);
var u64 = typeof(ulong);
var f32 = typeof(float);
const BindingFlags Imports = BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;

void Require(bool condition, string message)
{
    if (!condition) { throw new InvalidOperationException(message); }
}

var checkedImports = new HashSet<string>();

void CheckImport(string name, params Type[] parameters)
{
    checkedImports.Add(name);
    var method = bindings.GetMethod(name, Imports)
        ?? throw new InvalidOperationException($"missing import {name}");
    var import = method.GetCustomAttribute<DllImportAttribute>()
        ?? throw new InvalidOperationException($"missing DllImport {name}");
    Require(method.ReturnType == result, $"{name}: wrong result type");
    Require(method.GetParameters().Select(p => p.ParameterType).SequenceEqual(parameters),
        $"{name}: wrong complete parameter signature");
    Require(import.Value == "worldrunner_disunity_ffi", $"{name}: wrong native image");
    Require(import.EntryPoint == name && import.ExactSpelling, $"{name}: wrong entry point");
    Require(import.CallingConvention == CallingConvention.Cdecl, $"{name}: wrong calling convention");
}

void CheckLayout(Type type, int size, params (string Name, Type Type, int Offset)[] fields)
{
    Require(type.IsLayoutSequential, $"{type}: layout is not sequential");
    Require(Marshal.SizeOf(type) == size, $"{type}: wrong size");
    Require(type.GetFields(BindingFlags.Instance | BindingFlags.Public).Length == fields.Length,
        $"{type}: unexpected field count");
    foreach (var field in fields)
    {
        Require(type.GetField(field.Name)?.FieldType == field.Type, $"{type}.{field.Name}: wrong field type");
        Require(Marshal.OffsetOf(type, field.Name).ToInt32() == field.Offset,
            $"{type}.{field.Name}: wrong offset");
    }
}

CheckImport("disunity_abi_version", u32.MakePointerType());
CheckImport("disunity_world_create", u64.MakePointerType());
CheckImport("disunity_world_destroy", u64);
CheckImport("disunity_gameobject_create", u64, u64.MakePointerType());
CheckImport("disunity_gameobject_destroy", u64, u64);
CheckImport("disunity_gameobject_destroy_after", u64, u64, u64, u64);
CheckImport("disunity_component_destroy", u64, u64);
CheckImport("disunity_script_destroy", u64, u64);
CheckImport("disunity_transform_set_position", u64, u64, f32, f32, f32);
CheckImport("disunity_transform_set_rotation_y", u64, u64, f32);
CheckImport("disunity_command_buffer_submit", u64, command.MakePointerType(), u32);

CheckImport("disunity_error_message", u64, typeof(byte).MakePointerType(), u32, u32.MakePointerType());
CheckImport("disunity_store_statistics", u64.MakePointerType(), u64.MakePointerType());
CheckImport("disunity_world_export_objects", u64, state.MakePointerType(), u32, u32.MakePointerType());
var advance = AbiType("DisunityAdvance");
var clock = AbiType("DisunityClock");
var buffer = AbiType("DisunityBuffer");
var bytes = typeof(byte).MakePointerType();
CheckImport("disunity_abi_check", u32);
CheckImport("disunity_script_register", u64, u64, u64, u64.MakePointerType());
CheckImport("disunity_script_messages", u64, u64, u32);
CheckImport("disunity_script_execution_order", u64, u64, typeof(int));
CheckImport("disunity_object_wake", u64, u64, advance.MakePointerType());
CheckImport("disunity_construction_begin", u64, u64.MakePointerType());
CheckImport("disunity_construction_object_create", u64, u64, u64.MakePointerType());
CheckImport("disunity_construction_activate", u64, u64, advance.MakePointerType());
CheckImport("disunity_construction_abort", u64, u64);
CheckImport("disunity_world_advance", u64, u64, u64, advance.MakePointerType());
CheckImport("disunity_world_advance_teardown", u64, advance.MakePointerType());
CheckImport("disunity_world_resume", u64, u64, u32, bytes, u32, advance.MakePointerType());
CheckImport("disunity_world_clock", u64, clock.MakePointerType());
CheckImport("disunity_cleanup_flush", u64, advance.MakePointerType());
var worldTime = AbiType("DisunityTime");
CheckImport("disunity_world_time_read", u64, worldTime.MakePointerType());
CheckImport("disunity_world_time_write", u64, u32, u64, u64);
CheckImport("disunity_error_take", u64, buffer.MakePointerType());
CheckImport("disunity_buffer_copy", u64, bytes, u32, u32.MakePointerType());
CheckImport("disunity_buffer_free", u64);
CheckImport("disunity_gameobject_read", u64, u64, state.MakePointerType());
CheckImport("disunity_clone_create", u64, u64, u64, u64.MakePointerType(), u32.MakePointerType());
CheckImport("disunity_clone_copy", u64, u64, AbiType("DisunityCloneRow").MakePointerType(), u32, u32.MakePointerType());
CheckImport("disunity_clone_bind", u64, u64, u64, u64);
CheckImport("disunity_transform_parent", u64, u64, u64, u32, advance.MakePointerType());
CheckImport("disunity_transform_get_parent", u64, u64, u64.MakePointerType());
CheckImport("disunity_transform_children", u64, u64, u64.MakePointerType(), u32, u32.MakePointerType());
CheckImport("disunity_gameobject_set_active", u64, u64, u32, advance.MakePointerType());
CheckImport("disunity_clone_abort", u64, u64);
CheckImport("disunity_clone_activate", u64, u64, advance.MakePointerType());
CheckImport("disunity_callback_read", u64, u64, AbiType("DisunityCallback").MakePointerType());
CheckImport("disunity_callback_wait", u64, u64, u32, u64, u64);
CheckImport("disunity_coroutine_start", u64, u64, u32, u64, u64, u64.MakePointerType());
CheckImport("disunity_coroutine_stop", u64, u64);
CheckImport("disunity_coroutine_cancelled", u64, u64.MakePointerType());
CheckImport("disunity_input_push", u64, u64, u64, u32, u32, f32);
CheckImport("disunity_input_read", u64, u32, u32, u32.MakePointerType(), f32.MakePointerType());
CheckImport("disunity_input_pointer_push", u64, u64, u64, u32, u32, typeof(double), typeof(double));
CheckImport("disunity_input_pointer_read", u64, u32, u32, typeof(double).MakePointerType(), u32.MakePointerType(), typeof(double).MakePointerType());
CheckImport("disunity_input_text_push", u64, u64, u64, u32, typeof(byte).MakePointerType(), u32);
CheckImport("disunity_input_preedit_push", u64, u64, u64, typeof(byte).MakePointerType(), u32, u32.MakePointerType());
CheckImport("disunity_input_text_read", u64, u32, typeof(byte).MakePointerType(), u32, u32.MakePointerType());
CheckImport("disunity_input_preedit_read", u64, u32, typeof(byte).MakePointerType(), u32, u32.MakePointerType());
CheckImport("disunity_physics_create", u64, u64, u32, u64.MakePointerType());
CheckImport("disunity_body_write", u64, u64, AbiType("DisunityBody2d").MakePointerType());
CheckImport("disunity_body_read", u64, u64, AbiType("DisunityBody2d").MakePointerType());
CheckImport("disunity_collider_write", u64, u64, AbiType("DisunityCollider2d").MakePointerType());
CheckImport("disunity_collider_read", u64, u64, AbiType("DisunityCollider2d").MakePointerType());
CheckImport("disunity_physics_raycast", u64, f32, f32, f32, f32, f32, u32, AbiType("DisunityRayHit").MakePointerType());
CheckImport("disunity_physics_overlap_circle", u64, f32, f32, f32, u32, u64.MakePointerType());
CheckImport("disunity_physics_material_create", u64, u64.MakePointerType());
CheckImport("disunity_physics_material_read", u64, u64, AbiType("DisunityPhysicsMaterial2d").MakePointerType());
CheckImport("disunity_physics_material_write", u64, u64, AbiType("DisunityPhysicsMaterial2d").MakePointerType());
CheckImport("disunity_shared_material_read", u64, u64, u64.MakePointerType());
CheckImport("disunity_shared_material_write", u64, u64, u64);
CheckImport("disunity_font_register", u64, bytes, u32, u64.MakePointerType());
CheckImport("disunity_ui_camera_canvas_pose", u64, u64, u32, u32, AbiType("DisunityTransform").MakePointerType());
CheckImport("disunity_ui_camera_rect_matrix", u64, u64, u32, u32, AbiType("DisunityMatrix").MakePointerType());
CheckImport("disunity_ui_create", u64, u64, u32, u64, u64.MakePointerType());
CheckImport("disunity_rect_write", u64, u64, AbiType("DisunityRect").MakePointerType());
CheckImport("disunity_rect_read", u64, u64, AbiType("DisunityRect").MakePointerType());
CheckImport("disunity_canvas_write", u64, u64, AbiType("DisunityCanvas").MakePointerType());
CheckImport("disunity_canvas_scale_write", u64, u64, AbiType("DisunityCanvasScale").MakePointerType());
CheckImport("disunity_canvas_scale_read", u64, u64, AbiType("DisunityCanvasScale").MakePointerType());
CheckImport("disunity_canvas_scale_factor", u64, u64, u32, u32, f32.MakePointerType());
CheckImport("disunity_canvas_pixel_perfect_write", u64, u64, u32);
CheckImport("disunity_canvas_pixel_perfect_read", u64, u64, u32.MakePointerType());
CheckImport("disunity_text_style_write", u64, u64, AbiType("DisunityTextStyle").MakePointerType());
CheckImport("disunity_text_style_read", u64, u64, AbiType("DisunityTextStyle").MakePointerType());
CheckImport("disunity_tilemap_create", u64, u64, u64.MakePointerType());
CheckImport("disunity_tilemap_write", u64, u64, AbiType("DisunityTilemap").MakePointerType());
CheckImport("disunity_tilemap_read", u64, u64, AbiType("DisunityTilemap").MakePointerType());
CheckImport("disunity_tilemap_set_tile", u64, u64, u32, AbiType("DisunityTile").MakePointerType(), AbiType("DisunitySprite").MakePointerType());
CheckImport("disunity_tilemap_set_tile_shape", u64, u64, u32, f32.MakePointerType(), u32.MakePointerType(), u32);
CheckImport("disunity_tilemap_set_cells", u64, u64, AbiType("DisunityTileCell").MakePointerType(), u32);
CheckImport("disunity_tilemap_lighting_write", u64, u64, u32);
CheckImport("disunity_tilemap_lighting_read", u64, u64, u32.MakePointerType());
CheckImport("disunity_canvas_render_order", u64, u64, typeof(int).MakePointerType());
CheckImport("disunity_canvas_read", u64, u64, AbiType("DisunityCanvas").MakePointerType());
CheckImport("disunity_text_write", u64, u64, f32, bytes, u32);
CheckImport("disunity_text_read", u64, u64, bytes, u32, u32.MakePointerType(), f32.MakePointerType());
CheckImport("disunity_ui_rect", u64, u64, u32, u32, AbiType("DisunityRect").MakePointerType());
CheckImport("disunity_ui_watch_rect_size", u64, u64, u32);
var rectSizeChange = AbiType("DisunityRectSizeChange");
CheckImport("disunity_ui_take_rect_size_changes", u64, u32, u32, rectSizeChange.MakePointerType(), u32, u32.MakePointerType());
CheckLayout(rectSizeChange, 16, ("owner", u64, 0), ("width", f32, 8), ("height", f32, 12));
CheckImport("disunity_script_enabled", u64, u64, u32.MakePointerType());
CheckImport("disunity_script_active_and_enabled", u64, u64, u32.MakePointerType());
CheckImport("disunity_script_set_enabled", u64, u64, u32, advance.MakePointerType());
CheckImport("disunity_coroutine_ready", u64, u64);
CheckImport("disunity_transform_read", u64, u64, AbiType("DisunityTransform").MakePointerType());
CheckImport("disunity_transform_write", u64, u64, AbiType("DisunityTransform").MakePointerType());
CheckImport("disunity_object_text_write", u64, u64, u32, bytes, u32);
CheckImport("disunity_object_text_read", u64, u64, u32, bytes, u32, u32.MakePointerType());
CheckImport("disunity_object_flags", u64, u64, u32.MakePointerType());
CheckImport("disunity_object_layer_write", u64, u64, u32);
CheckImport("disunity_object_layer_read", u64, u64, u32.MakePointerType());
CheckImport("disunity_world_fixed_delta", u64, typeof(double).MakePointerType());
CheckImport("disunity_body_move_position", u64, u64, f32, f32);
CheckImport("disunity_rotation_read", u64, u64, f32.MakePointerType(), f32.MakePointerType(), f32.MakePointerType(), f32.MakePointerType());
CheckImport("disunity_rotation_write", u64, u64, f32, f32, f32, f32);
CheckImport("disunity_asset_create", u64, u64);
CheckImport("disunity_asset_destroy", u64, u64);
CheckImport("disunity_world_delayed_tasks", u64, u64, u32);
CheckImport("disunity_asset_alive", u64, u64, u32.MakePointerType());
CheckImport("disunity_asset_activate", u64, u64, advance.MakePointerType());
CheckImport("disunity_body_set_sleeping", u64, u64, u32);
CheckImport("disunity_body_sleeping", u64, u64, u32.MakePointerType());
CheckImport("disunity_body_interpolation_write", u64, u64, u32);
CheckImport("disunity_body_interpolation_read", u64, u64, u32.MakePointerType());
CheckImport("disunity_object_alive", u64, u64, u64.MakePointerType().MakePointerType(), u64.MakePointerType());
CheckImport("disunity_callback_check", u64, u64);
CheckImport("disunity_script_retained", u64, u64, u32.MakePointerType());
CheckImport("disunity_sprite_create", u64, u64, u64.MakePointerType());
CheckImport("disunity_sprite_read", u64, u64, AbiType("DisunitySprite").MakePointerType());
CheckImport("disunity_sprite_write", u64, u64, AbiType("DisunitySprite").MakePointerType());
CheckImport("disunity_sprite_bounds", u64, u64, AbiType("DisunityBounds").MakePointerType());
CheckImport("disunity_sprite_validate", AbiType("DisunitySprite").MakePointerType());
CheckImport("disunity_world_export_sprites", u64, AbiType("DisunitySprite").MakePointerType(), AbiType("DisunityMatrix").MakePointerType(), u32, u32.MakePointerType());
CheckImport("disunity_sprite_register", AbiType("DisunitySprite").MakePointerType());
CheckImport("disunity_camera_create", u64, u64, u64.MakePointerType());
CheckImport("disunity_camera_read", u64, u64, AbiType("DisunityCamera").MakePointerType());
CheckImport("disunity_camera_write", u64, u64, AbiType("DisunityCamera").MakePointerType());
CheckImport("disunity_light_create", u64, u64, u64.MakePointerType());
CheckImport("disunity_light_read", u64, u64, AbiType("DisunityLight").MakePointerType());
CheckImport("disunity_light_write", u64, u64, AbiType("DisunityLight").MakePointerType());
CheckImport("disunity_canvas_group_create", u64, u64, u64.MakePointerType());
CheckImport("disunity_canvas_group_read", u64, u64, AbiType("DisunityCanvasGroup").MakePointerType());
CheckImport("disunity_canvas_group_write", u64, u64, AbiType("DisunityCanvasGroup").MakePointerType());
CheckImport("disunity_canvas_renderer_create", u64, u64, u64.MakePointerType());
CheckImport("disunity_canvas_renderer_read", u64, u64, AbiType("DisunityCanvasRenderer").MakePointerType());
CheckImport("disunity_canvas_renderer_write", u64, u64, AbiType("DisunityCanvasRenderer").MakePointerType());
CheckImport("disunity_canvas_renderer_material_read", u64, u64, u32, u32, u64.MakePointerType());
CheckImport("disunity_canvas_renderer_material_write", u64, u64, u32, u32, u64, u64);
CheckImport("disunity_mesh_renderer_create", u64, u64, u32, u64.MakePointerType());
CheckImport("disunity_mesh_renderer_read", u64, u64, AbiType("DisunityMeshRenderer").MakePointerType());
CheckImport("disunity_sorting_group_read", u64, u64, AbiType("DisunitySortingGroup").MakePointerType());
CheckImport("disunity_mesh_renderer_write", u64, u64, AbiType("DisunityMeshRenderer").MakePointerType());
CheckImport("disunity_sorting_group_write", u64, u64, AbiType("DisunitySortingGroup").MakePointerType());
CheckImport("disunity_mesh_filter_create", u64, u64, u64.MakePointerType());
CheckImport("disunity_mesh_filter_read", u64, u64, u64.MakePointerType());
CheckImport("disunity_mesh_filter_write", u64, u64, u64);
CheckImport("disunity_canvas_renderer_depths", u64, u64, typeof(int).MakePointerType(), typeof(int).MakePointerType());
CheckImport("disunity_canvas_renderer_inherited_alpha", u64, u64, f32.MakePointerType());
CheckImport("disunity_camera_matrix_read", u64, u64, u32, f32.MakePointerType(), u32.MakePointerType());
CheckImport("disunity_camera_matrix_write", u64, u64, u32, f32.MakePointerType());
CheckImport("disunity_camera_target_buffers_read", u64, u64, u64.MakePointerType(), u32.MakePointerType(), u64.MakePointerType());
CheckImport("disunity_camera_target_buffers_write", u64, u64, u64.MakePointerType(), u32, u64);
CheckImport("disunity_presentation_prepare", u64, u32, u32, u64, AbiType("DisunityPresentation").MakePointerType());
CheckImport("disunity_presentation_screen", u64, u32, u32, u64, AbiType("DisunityPresentation").MakePointerType());
CheckImport("disunity_presentation_prepare_from_base", u64, AbiType("DisunityPrepareFromBase").MakePointerType(), AbiType("DisunityPresentation").MakePointerType());
CheckImport("disunity_presentation_prepare_profile", u64, AbiType("DisunityPrepareProfile").MakePointerType());
CheckImport("disunity_presentation_quad", u64, u32, AbiType("DisunityQuad").MakePointerType());
CheckImport("disunity_presentation_coverage", u64, u32, AbiType("DisunityCoverage").MakePointerType(), bytes, u32);
CheckImport("disunity_presentation_ui_count", u64, u32.MakePointerType(), u32.MakePointerType());
CheckImport("disunity_presentation_ui_draw", u64, u32, AbiType("DisunityUiDraw").MakePointerType(), AbiType("DisunityQuad").MakePointerType());
CheckImport("disunity_presentation_ui_coverage", u64, u32, AbiType("DisunityCoverage").MakePointerType(), bytes, u32);
CheckImport("disunity_texture_store", u64, u64, AbiType("DisunityTextureInfo").MakePointerType(), bytes, u32);
CheckImport("disunity_canvas_renderer_geometry_write", u64, u64, AbiType("DisunityUiVertex").MakePointerType(), u32, u32.MakePointerType(), u32);
CheckImport("disunity_canvas_renderer_texture_write", u64, u64, u64, u32, u64, u32);
CheckImport("disunity_canvas_renderer_geometry_read", u64, u64, AbiType("DisunityUiGraphicInfo").MakePointerType(), AbiType("DisunityUiVertex").MakePointerType(), u32);
CheckImport("disunity_texture_read", u64, u64, AbiType("DisunityTextureInfo").MakePointerType(), bytes, u32);
var meshInfo = AbiType("DisunityMeshInfo").MakePointerType();
var meshVertices = AbiType("DisunityMeshVertex").MakePointerType();
var meshRuns = AbiType("DisunityMeshSubMesh").MakePointerType();
var drawnSlots = AbiType("DisunityDrawnMaterial").MakePointerType();
CheckImport("disunity_mesh_store", u64, u64, meshInfo, meshVertices, u32.MakePointerType(), meshRuns);
CheckImport("disunity_mesh_read", u64, u64, meshInfo, meshVertices, u32.MakePointerType(), meshRuns);
var channelsInfo = AbiType("DisunityMeshChannelsInfo").MakePointerType();
var channelRecords = AbiType("DisunityMeshChannel").MakePointerType();
var channelRanges = AbiType("DisunityMeshRange").MakePointerType();
var samplerRecord = AbiType("DisunitySampler").MakePointerType();
CheckImport("disunity_mesh_channels_store", u64, channelsInfo, channelRecords, f32.MakePointerType(), u32.MakePointerType(), channelRanges);
CheckImport("disunity_mesh_channels_read", u64, channelsInfo, channelRecords, f32.MakePointerType(), u32.MakePointerType(), channelRanges);
CheckImport("disunity_texture_sampler_write", u64, u64, samplerRecord);
CheckImport("disunity_texture_sampler_read", u64, u64, samplerRecord);
CheckImport("disunity_mesh_filter_drawn_write", u64, u64, u64);
CheckImport("disunity_mesh_filter_drawn_read", u64, u64, u64.MakePointerType());
CheckImport("disunity_presentation_mesh_object", u64, u32, AbiType("DisunityMeshObject").MakePointerType(), AbiType("DisunityMatrix").MakePointerType(), drawnSlots, u32);
CheckImport("disunity_presentation_light_count", u64, u32.MakePointerType());
CheckImport("disunity_presentation_light", u64, u32, AbiType("DisunityLight").MakePointerType(), u64.MakePointerType(), AbiType("DisunityMatrix").MakePointerType());
CheckImport("disunity_presentation_render_shadows", u64, u32.MakePointerType());
CheckImport("disunity_face_load", u64, bytes, u32, u32, f32, u64.MakePointerType());
CheckImport("disunity_face_unload", u64, u64);
CheckImport("disunity_face_set_size", u64, u64, f32);
CheckImport("disunity_face_info", u64, u64, AbiType("DisunityFaceInfo").MakePointerType());
CheckImport("disunity_face_name", u64, u64, u32, bytes, u32, u32.MakePointerType());
CheckImport("disunity_face_glyph_index", u64, u64, u32, u32.MakePointerType());
CheckImport("disunity_face_glyph_metrics", u64, u64, u32, AbiType("DisunityGlyphMetrics").MakePointerType());
CheckImport("disunity_face_glyph_render", u64, u64, AbiType("DisunityGlyphRender").MakePointerType(), bytes, u32);
CheckImport("disunity_face_pairs", u64, u64, u32.MakePointerType(), u32, AbiType("DisunityGlyphPair").MakePointerType(), u32.MakePointerType());
CheckImport("disunity_animation_clip_register", u64, u64, f32, f32, typeof(uint), AbiType("DisunityTransformCurve").MakePointerType(), typeof(uint), AbiType("DisunityUnsupportedCurve").MakePointerType(), typeof(uint), u64.MakePointerType());
CheckImport("disunity_animation_controller_register", u64, u64, AbiType("DisunityControllerState").MakePointerType(), typeof(uint), typeof(uint), u64.MakePointerType());
CheckImport("disunity_animator_controller_write", u64, u64, u64);
CheckImport("disunity_animator_play", u64, u64, typeof(int), f32);
CheckImport("disunity_animator_play_fixed", u64, u64, typeof(int), f32);
CheckImport("disunity_animator_has_state", u64, u64, typeof(int), typeof(uint).MakePointerType());
CheckImport("disunity_animator_speed_write", u64, u64, f32);
CheckImport("disunity_animator_speed_read", u64, u64, f32.MakePointerType());
CheckImport("disunity_animator_pause", u64, u64);
CheckImport("disunity_animator_resume", u64, u64);
CheckImport("disunity_animator_state_read", u64, u64, AbiType("DisunityAnimatorState").MakePointerType());
CheckImport("disunity_animator_diagnostics_count", u64, u64, typeof(uint).MakePointerType());
CheckImport("disunity_camera_layer_create", u64, u64, u32, u64.MakePointerType());
CheckImport("disunity_camera_layer_read", u64, u64, u32.MakePointerType());
CheckImport("disunity_camera_layer_write", u64, u64, u32);
CheckImport("disunity_audio_listener_count", u64, u32.MakePointerType());
CheckImport("disunity_light2d_read", u64, u64, u32, f32.MakePointerType());
CheckImport("disunity_light2d_write", u64, u64, u32, f32);
CheckImport("disunity_camera_data_read", u64, u64, u32, u32.MakePointerType());
CheckImport("disunity_camera_data_write", u64, u64, u32, u32);
CheckImport("disunity_light2d_layers", u64, u64, typeof(int).MakePointerType(), u32);
CheckImport("disunity_light2d_layers_read", u64, u64, typeof(int).MakePointerType(), u32, u32.MakePointerType());
CheckImport("disunity_light2d_color", u64, u64, f32, f32, f32, f32);
CheckImport("disunity_input_axis_register", u64, u32, bytes, u32, AbiType("DisunityInputAxis").MakePointerType());
CheckImport("disunity_input_axis_read", u64, u32, bytes, u32, u32, f32.MakePointerType());
CheckImport("disunity_input_axis_id", u64, bytes, u32, u32.MakePointerType());
var textureSlot = AbiType("DisunityTextureSlot").MakePointerType();
var renderTextureRecord = AbiType("DisunityRenderTexture").MakePointerType();
var offscreenWork = AbiType("DisunityOffscreenWork").MakePointerType();
CheckImport("disunity_shader_create", u64, bytes, u32, u64.MakePointerType());
CheckImport("disunity_shader_source_write", u64, u64, bytes, u32, typeof(long));
CheckImport("disunity_shader_destroy", u64, u64);
CheckImport("disunity_material_create", u64, u64, u64.MakePointerType());
CheckImport("disunity_material_destroy", u64, u64);
CheckImport("disunity_material_shader_write", u64, u64, u64);
CheckImport("disunity_material_render_queue_write", u64, u64, typeof(int));
CheckImport("disunity_material_pass_write", u64, u64, bytes, u32, u32);
CheckImport("disunity_material_read", u64, u64, AbiType("DisunityMaterialInfo").MakePointerType());
CheckImport("disunity_material_set_pass", u64, u64, u32);
CheckImport("disunity_material_set_buffer", u64, u64, bytes, u32, u64);
CheckImport("disunity_active_pass_read", u64, AbiType("DisunityActivePass").MakePointerType());
CheckImport("disunity_render_texture_create", u64, renderTextureRecord, u64.MakePointerType());
CheckImport("disunity_render_texture_write", u64, u64, renderTextureRecord);
CheckImport("disunity_render_texture_read", u64, u64, renderTextureRecord);
CheckImport("disunity_render_texture_destroy", u64, u64);
CheckImport("disunity_mesh_renderer_materials_write", u64, u64, u64.MakePointerType(), u32);
CheckImport("disunity_mesh_renderer_materials_read", u64, u64, u64.MakePointerType(), u32, u32.MakePointerType());
CheckImport("disunity_mesh_renderer_slot_block_target", u64, u64, u32, u64.MakePointerType());
CheckImport("disunity_skinned_renderer_write", u64, u64, u64, u64, f32.MakePointerType());
CheckImport("disunity_shader_float_write", u64, u32, u64, bytes, u32, f32);
CheckImport("disunity_shader_int_write", u64, u32, u64, bytes, u32, typeof(int));
CheckImport("disunity_shader_vector_write", u64, u32, u64, bytes, u32, f32.MakePointerType());
CheckImport("disunity_shader_matrix_write", u64, u32, u64, bytes, u32, f32.MakePointerType());
CheckImport("disunity_shader_texture_write", u64, u32, u64, bytes, u32, textureSlot);
CheckImport("disunity_shader_properties_clear", u64, u32, u64);
CheckImport("disunity_shader_keyword_write", u64, u32, u64, bytes, u32, u32);
CheckImport("disunity_shader_keyword_read", u64, u32, u64, bytes, u32, u32.MakePointerType());
CheckImport("disunity_shader_property_read", u64, u32, u64, bytes, u32, AbiType("DisunityPropertyRead").MakePointerType());
CheckImport("disunity_offscreen_record", u64, offscreenWork);
var targetRef = AbiType("DisunityTargetRef").MakePointerType();
CheckImport("disunity_offscreen_set_render_target", u64, targetRef, u32, targetRef, u32, typeof(int), typeof(int));
CheckImport("disunity_offscreen_clear_render_target", u64, u32, f32.MakePointerType(), f32, u32);
CheckImport("disunity_offscreen_set_global_texture", u64, bytes, u32, textureSlot);
CheckImport("disunity_shader_global_vector_array_write", u64, bytes, u32, f32.MakePointerType(), u32);
CheckImport("disunity_shader_global_matrix_array_write", u64, bytes, u32, f32.MakePointerType(), u32);
CheckImport("disunity_offscreen_allocate_temporary", u64, typeof(int), renderTextureRecord);
CheckImport("disunity_offscreen_release_temporary", u64, typeof(int));
CheckImport("disunity_offscreen_cull", u64, u64, u64, u32, f32.MakePointerType(), u32, u32);
CheckImport("disunity_offscreen_setup_camera", u64, u64, f32.MakePointerType(), targetRef, u64.MakePointerType(), u32);
CheckImport("disunity_offscreen_set_view_projection", u64, f32.MakePointerType(), f32.MakePointerType());
CheckImport("disunity_offscreen_set_viewport", u64, f32, f32, f32, f32);
CheckImport("disunity_offscreen_enable_scissor", u64, f32, f32, f32, f32);
CheckImport("disunity_offscreen_disable_scissor", u64);
CheckImport("disunity_offscreen_set_depth_bias", u64, f32, f32);
CheckImport("disunity_offscreen_draw_mesh", u64, u64, f32.MakePointerType(), u64, u32, typeof(int));
CheckImport("disunity_offscreen_draw_mesh_instanced", u64, u64, f32.MakePointerType(), u64, u32, typeof(int), u32);
CheckImport("disunity_offscreen_draw_mesh_indirect", u64, u64, f32.MakePointerType(), u64, u32, typeof(int), u64, u64);
CheckImport("disunity_offscreen_draw_procedural", u64, f32.MakePointerType(), u64, typeof(int), u32, typeof(int), typeof(int));
CheckImport("disunity_offscreen_generate_mips", u64, u64);
CheckImport("disunity_offscreen_draw_mesh_batch", u64, AbiType("DisunityDrawBatch").MakePointerType(), bytes, u32.MakePointerType(), u32.MakePointerType(), bytes);
CheckImport("disunity_renderer_list_create_draw", u64, AbiType("DisunityDrawRendererList").MakePointerType(), bytes, u64.MakePointerType());
CheckImport("disunity_renderer_list_create_shadow", u64, AbiType("DisunityShadowRendererList").MakePointerType(), f32.MakePointerType(), u64.MakePointerType());
CheckImport("disunity_shadow_casters", u64, AbiType("DisunityShadowSource").MakePointerType(), u32, AbiType("DisunityShadowCaster").MakePointerType(), u32, u32.MakePointerType());
CheckImport("disunity_shadow_mesh_bounds_write", u64, u64, f32.MakePointerType());
CheckImport("disunity_shadow_query", AbiType("DisunityShadowRequest").MakePointerType(), f32.MakePointerType(), AbiType("DisunityShadowCaster").MakePointerType(), AbiType("DisunityShadowResult").MakePointerType(), f32.MakePointerType());
CheckImport("disunity_offscreen_draw_renderer_list", u64, u64);
CheckImport("disunity_offscreen_draw_ui_overlay", u64);
CheckImport("disunity_offscreen_draw_skybox", u64, u64, u64, f32.MakePointerType(), f32.MakePointerType());
CheckImport("disunity_render_texture_read_pixels", u64, u64, u32, u32, u32, u32, u64.MakePointerType());
CheckImport("disunity_render_texture_pixels_write", u64, u64, f32.MakePointerType(), u32);
var takePixels = bindings.GetMethod("disunity_render_texture_pixels_take", Imports)
    ?? throw new InvalidOperationException("missing readback visitor import");
var pixelVisitor = takePixels.GetParameters()[2].ParameterType;
var context = typeof(void).MakePointerType();
Require(pixelVisitor.IsUnmanagedFunctionPointer && pixelVisitor.GetFunctionPointerReturnType() == typeof(void)
    && pixelVisitor.GetFunctionPointerParameterTypes().SequenceEqual(new[] { context, f32.MakePointerType(), u32 }),
    "disunity_render_texture_pixels_take: wrong visitor signature");
CheckImport("disunity_render_texture_pixels_take", u64, u64, pixelVisitor, context);
var computeKernel = AbiType("DisunityComputeKernel");
var computeShaderInfo = AbiType("DisunityComputeShaderInfo");
var computeBufferInfo = AbiType("DisunityComputeBufferInfo");
var i32 = typeof(int);
CheckImport("disunity_shader_read", u64, u64, AbiType("DisunityShaderInfo").MakePointerType(), bytes);
CheckImport("disunity_compute_shader_create", u64, AbiType("DisunityComputeShaderDesc").MakePointerType(), bytes, u32, computeKernel.MakePointerType(), u64.MakePointerType());
CheckImport("disunity_compute_shader_destroy", u64, u64);
CheckImport("disunity_compute_shader_read", u64, u64, computeShaderInfo.MakePointerType(), computeKernel.MakePointerType(), bytes);
CheckImport("disunity_compute_kernel_size_write", u64, u64, u32, u32, u32, u32);
CheckImport("disunity_compute_buffer_create", u64, AbiType("DisunityComputeBufferDesc").MakePointerType(), u64.MakePointerType());
CheckImport("disunity_compute_buffer_destroy", u64, u64);
CheckImport("disunity_compute_buffer_info", u64, u64, computeBufferInfo.MakePointerType());
CheckImport("disunity_compute_buffer_write", u64, u64, u64, bytes, u32);
CheckImport("disunity_compute_buffer_read", u64, u64, u64, bytes, u32);
CheckImport("disunity_compute_float_write", u64, u64, i32, bytes, u32, f32);
CheckImport("disunity_compute_int_write", u64, u64, i32, bytes, u32, i32);
CheckImport("disunity_compute_vector_write", u64, u64, i32, bytes, u32, f32.MakePointerType());
CheckImport("disunity_environment_read", u64, AbiType("DisunityEnvironment").MakePointerType());
CheckImport("disunity_environment_write", u64, AbiType("DisunityEnvironment").MakePointerType());
CheckImport("disunity_compute_matrix_write", u64, u64, i32, bytes, u32, f32.MakePointerType());
CheckImport("disunity_compute_texture_write", u64, u64, i32, bytes, u32, textureSlot);
CheckImport("disunity_compute_texture_global_write", u64, u64, i32, AbiType("DisunityComputeGlobalTexture").MakePointerType(), bytes);
CheckImport("disunity_compute_buffer_bind", u64, u64, u32, bytes, u32, u64);
CheckImport("disunity_compute_dispatch", u64, u64, u32, u32, u32, u32);
var flushRegister = bindings.GetMethod("disunity_gpu_flush_register", Imports) ?? throw new InvalidOperationException("missing import disunity_gpu_flush_register");
var flushParameters = flushRegister.GetParameters().Select(p => p.ParameterType).ToArray();
Require(flushParameters.Length == 3 && flushParameters[0] == u64 && flushParameters[1].IsFunctionPointer && flushParameters[2] == u64
    && flushRegister.ReturnType == result, "disunity_gpu_flush_register: wrong complete parameter signature");
checkedImports.Add("disunity_gpu_flush_register");
var flushDefault = bindings.GetMethod("disunity_gpu_flush_register_default", Imports) ?? throw new InvalidOperationException("missing import disunity_gpu_flush_register_default");
var defaultParameters = flushDefault.GetParameters().Select(p => p.ParameterType).ToArray();
Require(defaultParameters.Length == 2 && defaultParameters[0].IsFunctionPointer && defaultParameters[1] == u64 && flushDefault.ReturnType == result,
    "disunity_gpu_flush_register_default: wrong complete parameter signature");
checkedImports.Add("disunity_gpu_flush_register_default");
CheckImport("disunity_gpu_flush", u64);
CheckImport("disunity_job_workers", u32.MakePointerType());
var jobSubmit = bindings.GetMethod("disunity_job_submit", Imports) ?? throw new InvalidOperationException("missing import disunity_job_submit");
var submitParameters = jobSubmit.GetParameters().Select(p => p.ParameterType).ToArray();
Require(submitParameters.Length == 2 && submitParameters[0].IsFunctionPointer && submitParameters[1] == u32 && jobSubmit.ReturnType == result,
    "disunity_job_submit: wrong complete parameter signature");
checkedImports.Add("disunity_job_submit");
CheckImport("disunity_profile_graphics_update", u64, u64);
CheckImport("disunity_profile_graphics_report", u64);
CheckImport("disunity_presentation_revisions_address", u64.MakePointerType().MakePointerType());
var unverified = bindings.GetMethods(Imports).Select(method => method.Name).Except(checkedImports).ToArray();
Require(unverified.Length == 0, $"native imports without a signature check: {string.Join(", ", unverified)}");
AbiType("NativeLayouts").GetMethod("Verify", BindingFlags.Static | BindingFlags.NonPublic)!.Invoke(null, null);
ManagedTestCatalog.RunPrelude();

CheckLayout(result, 16, ("code", typeof(int), 0), ("detail", u64, 8));
CheckLayout(command, 24, ("object", u64, 0), ("kind", u32, 8),
    ("x", f32, 12), ("y", f32, 16), ("z", f32, 20));
CheckLayout(state, 32, ("object", u64, 0), ("x", f32, 8), ("y", f32, 12),
    ("z", f32, 16), ("rotation_y_radians", f32, 20), ("material_slot", u32, 24));
CheckLayout(advance, 32, ("kind", u32, 0), ("message", u32, 4), ("ticket", u64, 8), ("script", u64, 16), ("frame", u64, 24));
CheckLayout(clock, 24, ("delta", typeof(double), 0), ("time", typeof(double), 8), ("frame", u64, 16));
CheckLayout(worldTime, 40, ("unscaled_delta", typeof(double), 0), ("unscaled_time", typeof(double), 8), ("smooth_delta", typeof(double), 16),
    ("time_scale", typeof(double), 24), ("maximum_delta", typeof(double), 32));
CheckLayout(buffer, 16, ("handle", u64, 0), ("length", u32, 8));
Console.WriteLine($"PASS: all {checkedImports.Count} native import signatures and generated ABI layout expectations");
if (ManagedTestCatalog.TryRunArguments(args, early: false))
{
    return;
}
if (args.Length != 1)
{
    throw new ArgumentException("explicit native library path required");
}
ManagedTestCatalog.RunFull(args[0]);
