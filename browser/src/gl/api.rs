//! What pages see of WebGL: the contexts' methods and constants.
use super::glsl::{Dim, Ty, B};
use super::raster::*;
use super::tex::*;
use super::*;
use crate::bind::*;
use crate::elem::get;
use crate::page::pg;
use js::object::*;
use js::value::*;
use js::{Res, Vm};

type Id = crate::dom::Id;
const OK: Res = Ok(Value::UNDEF);
const NULL: Res = Ok(Value::NULL);

// ---- constants ----
static NAMES: &str = "DEPTH_BUFFER_BIT 100 STENCIL_BUFFER_BIT 400 COLOR_BUFFER_BIT 4000 POINTS 0 LINES 1 LINE_LOOP 2 LINE_STRIP 3 TRIANGLES 4 TRIANGLE_STRIP 5 TRIANGLE_FAN 6 ZERO 0 ONE 1 SRC_COLOR 300 ONE_MINUS_SRC_COLOR 301 SRC_ALPHA 302 ONE_MINUS_SRC_ALPHA 303 DST_ALPHA 304 ONE_MINUS_DST_ALPHA 305 DST_COLOR 306 ONE_MINUS_DST_COLOR 307 SRC_ALPHA_SATURATE 308 FUNC_ADD 8006 BLEND_EQUATION 8009 BLEND_EQUATION_RGB 8009 BLEND_EQUATION_ALPHA 883D FUNC_SUBTRACT 800A FUNC_REVERSE_SUBTRACT 800B BLEND_DST_RGB 80C8 BLEND_SRC_RGB 80C9 BLEND_DST_ALPHA 80CA BLEND_SRC_ALPHA 80CB CONSTANT_COLOR 8001 ONE_MINUS_CONSTANT_COLOR 8002 CONSTANT_ALPHA 8003 ONE_MINUS_CONSTANT_ALPHA 8004 BLEND_COLOR 8005 ARRAY_BUFFER 8892 ELEMENT_ARRAY_BUFFER 8893 ARRAY_BUFFER_BINDING 8894 ELEMENT_ARRAY_BUFFER_BINDING 8895 STREAM_DRAW 88E0 STATIC_DRAW 88E4 DYNAMIC_DRAW 88E8 BUFFER_SIZE 8764 BUFFER_USAGE 8765 CURRENT_VERTEX_ATTRIB 8626 FRONT 404 BACK 405 FRONT_AND_BACK 408 CULL_FACE B44 BLEND BE2 DITHER BD0 STENCIL_TEST B90 DEPTH_TEST B71 SCISSOR_TEST C11 POLYGON_OFFSET_FILL 8037 SAMPLE_ALPHA_TO_COVERAGE 809E SAMPLE_COVERAGE 80A0 NO_ERROR 0 INVALID_ENUM 500 INVALID_VALUE 501 INVALID_OPERATION 502 OUT_OF_MEMORY 505 CW 900 CCW 901 LINE_WIDTH B21 ALIASED_POINT_SIZE_RANGE 846D ALIASED_LINE_WIDTH_RANGE 846E CULL_FACE_MODE B45 FRONT_FACE B46 DEPTH_RANGE B70 DEPTH_WRITEMASK B72 DEPTH_CLEAR_VALUE B73 DEPTH_FUNC B74 STENCIL_CLEAR_VALUE B91 STENCIL_FUNC B92 STENCIL_FAIL B94 STENCIL_PASS_DEPTH_FAIL B95 STENCIL_PASS_DEPTH_PASS B96 STENCIL_REF B97 STENCIL_VALUE_MASK B93 STENCIL_WRITEMASK B98 STENCIL_BACK_FUNC 8800 STENCIL_BACK_FAIL 8801 STENCIL_BACK_PASS_DEPTH_FAIL 8802 STENCIL_BACK_PASS_DEPTH_PASS 8803 STENCIL_BACK_REF 8CA3 STENCIL_BACK_VALUE_MASK 8CA4 STENCIL_BACK_WRITEMASK 8CA5 VIEWPORT BA2 SCISSOR_BOX C10 COLOR_CLEAR_VALUE C22 COLOR_WRITEMASK C23 UNPACK_ALIGNMENT CF5 PACK_ALIGNMENT D05 MAX_TEXTURE_SIZE D33 MAX_VIEWPORT_DIMS D3A SUBPIXEL_BITS D50 RED_BITS D52 GREEN_BITS D53 BLUE_BITS D54 ALPHA_BITS D55 DEPTH_BITS D56 STENCIL_BITS D57 POLYGON_OFFSET_UNITS 2A00 POLYGON_OFFSET_FACTOR 8038 TEXTURE_BINDING_2D 8069 SAMPLE_BUFFERS 80A8 SAMPLES 80A9 SAMPLE_COVERAGE_VALUE 80AA SAMPLE_COVERAGE_INVERT 80AB COMPRESSED_TEXTURE_FORMATS 86A3 DONT_CARE 1100 FASTEST 1101 NICEST 1102 GENERATE_MIPMAP_HINT 8192 BYTE 1400 UNSIGNED_BYTE 1401 SHORT 1402 UNSIGNED_SHORT 1403 INT 1404 UNSIGNED_INT 1405 FLOAT 1406 DEPTH_COMPONENT 1902 ALPHA 1906 RGB 1907 RGBA 1908 LUMINANCE 1909 LUMINANCE_ALPHA 190A UNSIGNED_SHORT_4_4_4_4 8033 UNSIGNED_SHORT_5_5_5_1 8034 UNSIGNED_SHORT_5_6_5 8363 FRAGMENT_SHADER 8B30 VERTEX_SHADER 8B31 MAX_VERTEX_ATTRIBS 8869 MAX_VERTEX_UNIFORM_VECTORS 8DFB MAX_VARYING_VECTORS 8DFC MAX_COMBINED_TEXTURE_IMAGE_UNITS 8B4D MAX_VERTEX_TEXTURE_IMAGE_UNITS 8B4C MAX_TEXTURE_IMAGE_UNITS 8872 MAX_FRAGMENT_UNIFORM_VECTORS 8DFD SHADER_TYPE 8B4F DELETE_STATUS 8B80 LINK_STATUS 8B82 VALIDATE_STATUS 8B83 ATTACHED_SHADERS 8B85 ACTIVE_UNIFORMS 8B86 ACTIVE_ATTRIBUTES 8B89 SHADING_LANGUAGE_VERSION 8B8C CURRENT_PROGRAM 8B8D NEVER 200 LESS 201 EQUAL 202 LEQUAL 203 GREATER 204 NOTEQUAL 205 GEQUAL 206 ALWAYS 207 KEEP 1E00 REPLACE 1E01 INCR 1E02 DECR 1E03 INVERT 150A INCR_WRAP 8507 DECR_WRAP 8508 VENDOR 1F00 RENDERER 1F01 VERSION 1F02 NEAREST 2600 LINEAR 2601 NEAREST_MIPMAP_NEAREST 2700 LINEAR_MIPMAP_NEAREST 2701 NEAREST_MIPMAP_LINEAR 2702 LINEAR_MIPMAP_LINEAR 2703 TEXTURE_MAG_FILTER 2800 TEXTURE_MIN_FILTER 2801 TEXTURE_WRAP_S 2802 TEXTURE_WRAP_T 2803 TEXTURE_2D DE1 TEXTURE 1702 TEXTURE_CUBE_MAP 8513 TEXTURE_BINDING_CUBE_MAP 8514 TEXTURE_CUBE_MAP_POSITIVE_X 8515 TEXTURE_CUBE_MAP_NEGATIVE_X 8516 TEXTURE_CUBE_MAP_POSITIVE_Y 8517 TEXTURE_CUBE_MAP_NEGATIVE_Y 8518 TEXTURE_CUBE_MAP_POSITIVE_Z 8519 TEXTURE_CUBE_MAP_NEGATIVE_Z 851A MAX_CUBE_MAP_TEXTURE_SIZE 851C ACTIVE_TEXTURE 84E0 REPEAT 2901 CLAMP_TO_EDGE 812F MIRRORED_REPEAT 8370 FLOAT_VEC2 8B50 FLOAT_VEC3 8B51 FLOAT_VEC4 8B52 INT_VEC2 8B53 INT_VEC3 8B54 INT_VEC4 8B55 BOOL 8B56 BOOL_VEC2 8B57 BOOL_VEC3 8B58 BOOL_VEC4 8B59 FLOAT_MAT2 8B5A FLOAT_MAT3 8B5B FLOAT_MAT4 8B5C SAMPLER_2D 8B5E SAMPLER_CUBE 8B60 VERTEX_ATTRIB_ARRAY_ENABLED 8622 VERTEX_ATTRIB_ARRAY_SIZE 8623 VERTEX_ATTRIB_ARRAY_STRIDE 8624 VERTEX_ATTRIB_ARRAY_TYPE 8625 VERTEX_ATTRIB_ARRAY_NORMALIZED 886A VERTEX_ATTRIB_ARRAY_POINTER 8645 VERTEX_ATTRIB_ARRAY_BUFFER_BINDING 889F IMPLEMENTATION_COLOR_READ_TYPE 8B9A IMPLEMENTATION_COLOR_READ_FORMAT 8B9B COMPILE_STATUS 8B81 LOW_FLOAT 8DF0 MEDIUM_FLOAT 8DF1 HIGH_FLOAT 8DF2 LOW_INT 8DF3 MEDIUM_INT 8DF4 HIGH_INT 8DF5 FRAMEBUFFER 8D40 RENDERBUFFER 8D41 RGBA4 8056 RGB5_A1 8057 RGBA8 8058 RGB565 8D62 DEPTH_COMPONENT16 81A5 STENCIL_INDEX8 8D48 DEPTH_STENCIL 84F9 RENDERBUFFER_WIDTH 8D42 RENDERBUFFER_HEIGHT 8D43 RENDERBUFFER_INTERNAL_FORMAT 8D44 RENDERBUFFER_RED_SIZE 8D50 RENDERBUFFER_GREEN_SIZE 8D51 RENDERBUFFER_BLUE_SIZE 8D52 RENDERBUFFER_ALPHA_SIZE 8D53 RENDERBUFFER_DEPTH_SIZE 8D54 RENDERBUFFER_STENCIL_SIZE 8D55 FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE 8CD0 FRAMEBUFFER_ATTACHMENT_OBJECT_NAME 8CD1 FRAMEBUFFER_ATTACHMENT_TEXTURE_LEVEL 8CD2 FRAMEBUFFER_ATTACHMENT_TEXTURE_CUBE_MAP_FACE 8CD3 COLOR_ATTACHMENT0 8CE0 DEPTH_ATTACHMENT 8D00 STENCIL_ATTACHMENT 8D20 DEPTH_STENCIL_ATTACHMENT 821A NONE 0 FRAMEBUFFER_COMPLETE 8CD5 FRAMEBUFFER_INCOMPLETE_ATTACHMENT 8CD6 FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT 8CD7 FRAMEBUFFER_INCOMPLETE_DIMENSIONS 8CD9 FRAMEBUFFER_UNSUPPORTED 8CDD FRAMEBUFFER_BINDING 8CA6 RENDERBUFFER_BINDING 8CA7 MAX_RENDERBUFFER_SIZE 84E8 INVALID_FRAMEBUFFER_OPERATION 506 UNPACK_FLIP_Y_WEBGL 9240 UNPACK_PREMULTIPLY_ALPHA_WEBGL 9241 CONTEXT_LOST_WEBGL 9242 UNPACK_COLORSPACE_CONVERSION_WEBGL 9243 BROWSER_DEFAULT_WEBGL 9244";
static NAMES2: &str = "READ_BUFFER C02 UNPACK_ROW_LENGTH CF2 UNPACK_SKIP_ROWS CF3 UNPACK_SKIP_PIXELS CF4 PACK_ROW_LENGTH D02 PACK_SKIP_ROWS D03 PACK_SKIP_PIXELS D04 COLOR 1800 DEPTH 1801 STENCIL 1802 RED 1903 RGB8 8051 RGB10_A2 8059 TEXTURE_BINDING_3D 806A UNPACK_SKIP_IMAGES 806D UNPACK_IMAGE_HEIGHT 806E TEXTURE_3D 806F TEXTURE_WRAP_R 8072 MAX_3D_TEXTURE_SIZE 8073 UNSIGNED_INT_2_10_10_10_REV 8368 MAX_ELEMENTS_VERTICES 80E8 MAX_ELEMENTS_INDICES 80E9 TEXTURE_MIN_LOD 813A TEXTURE_MAX_LOD 813B TEXTURE_BASE_LEVEL 813C TEXTURE_MAX_LEVEL 813D MIN 8007 MAX 8008 DEPTH_COMPONENT24 81A6 MAX_TEXTURE_LOD_BIAS 84FD TEXTURE_COMPARE_MODE 884C TEXTURE_COMPARE_FUNC 884D CURRENT_QUERY 8865 QUERY_RESULT 8866 QUERY_RESULT_AVAILABLE 8867 STREAM_READ 88E1 STREAM_COPY 88E2 STATIC_READ 88E5 STATIC_COPY 88E6 DYNAMIC_READ 88E9 DYNAMIC_COPY 88EA MAX_DRAW_BUFFERS 8824 DRAW_BUFFER0 8825 MAX_FRAGMENT_UNIFORM_COMPONENTS 8B49 MAX_VERTEX_UNIFORM_COMPONENTS 8B4A SAMPLER_3D 8B5F SAMPLER_2D_SHADOW 8B62 FRAGMENT_SHADER_DERIVATIVE_HINT 8B8B PIXEL_PACK_BUFFER 88EB PIXEL_UNPACK_BUFFER 88EC PIXEL_PACK_BUFFER_BINDING 88ED PIXEL_UNPACK_BUFFER_BINDING 88EF FLOAT_MAT2x3 8B65 FLOAT_MAT2x4 8B66 FLOAT_MAT3x2 8B67 FLOAT_MAT3x4 8B68 FLOAT_MAT4x2 8B69 FLOAT_MAT4x3 8B6A SRGB 8C40 SRGB8 8C41 SRGB8_ALPHA8 8C43 COMPARE_REF_TO_TEXTURE 884E RGBA32F 8814 RGB32F 8815 RGBA16F 881A RGB16F 881B VERTEX_ATTRIB_ARRAY_INTEGER 88FD MAX_ARRAY_TEXTURE_LAYERS 88FF MIN_PROGRAM_TEXEL_OFFSET 8904 MAX_PROGRAM_TEXEL_OFFSET 8905 MAX_VARYING_COMPONENTS 8B4B TEXTURE_2D_ARRAY 8C1A TEXTURE_BINDING_2D_ARRAY 8C1D R11F_G11F_B10F 8C3A UNSIGNED_INT_10F_11F_11F_REV 8C3B RGB9_E5 8C3D UNSIGNED_INT_5_9_9_9_REV 8C3E TRANSFORM_FEEDBACK_BUFFER_MODE 8C7F MAX_TRANSFORM_FEEDBACK_SEPARATE_COMPONENTS 8C80 TRANSFORM_FEEDBACK_VARYINGS 8C83 TRANSFORM_FEEDBACK_BUFFER_START 8C84 TRANSFORM_FEEDBACK_BUFFER_SIZE 8C85 TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN 8C88 RASTERIZER_DISCARD 8C89 MAX_TRANSFORM_FEEDBACK_INTERLEAVED_COMPONENTS 8C8A MAX_TRANSFORM_FEEDBACK_SEPARATE_ATTRIBS 8C8B INTERLEAVED_ATTRIBS 8C8C SEPARATE_ATTRIBS 8C8D TRANSFORM_FEEDBACK_BUFFER 8C8E TRANSFORM_FEEDBACK_BUFFER_BINDING 8C8F RGBA32UI 8D70 RGB32UI 8D71 RGBA16UI 8D76 RGB16UI 8D77 RGBA8UI 8D7C RGB8UI 8D7D RGBA32I 8D82 RGB32I 8D83 RGBA16I 8D88 RGB16I 8D89 RGBA8I 8D8E RGB8I 8D8F RED_INTEGER 8D94 RGB_INTEGER 8D98 RGBA_INTEGER 8D99 SAMPLER_2D_ARRAY 8DC1 SAMPLER_2D_ARRAY_SHADOW 8DC4 SAMPLER_CUBE_SHADOW 8DC5 UNSIGNED_INT_VEC2 8DC6 UNSIGNED_INT_VEC3 8DC7 UNSIGNED_INT_VEC4 8DC8 INT_SAMPLER_2D 8DCA INT_SAMPLER_3D 8DCB INT_SAMPLER_CUBE 8DCC INT_SAMPLER_2D_ARRAY 8DCF UNSIGNED_INT_SAMPLER_2D 8DD2 UNSIGNED_INT_SAMPLER_3D 8DD3 UNSIGNED_INT_SAMPLER_CUBE 8DD4 UNSIGNED_INT_SAMPLER_2D_ARRAY 8DD7 DEPTH_COMPONENT32F 8CAC DEPTH32F_STENCIL8 8CAD FLOAT_32_UNSIGNED_INT_24_8_REV 8DAD FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING 8210 FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE 8211 FRAMEBUFFER_ATTACHMENT_RED_SIZE 8212 FRAMEBUFFER_ATTACHMENT_GREEN_SIZE 8213 FRAMEBUFFER_ATTACHMENT_BLUE_SIZE 8214 FRAMEBUFFER_ATTACHMENT_ALPHA_SIZE 8215 FRAMEBUFFER_ATTACHMENT_DEPTH_SIZE 8216 FRAMEBUFFER_ATTACHMENT_STENCIL_SIZE 8217 FRAMEBUFFER_DEFAULT 8218 UNSIGNED_INT_24_8 84FA DEPTH24_STENCIL8 88F0 UNSIGNED_NORMALIZED 8C17 DRAW_FRAMEBUFFER_BINDING 8CA6 READ_FRAMEBUFFER 8CA8 DRAW_FRAMEBUFFER 8CA9 READ_FRAMEBUFFER_BINDING 8CAA RENDERBUFFER_SAMPLES 8CAB FRAMEBUFFER_ATTACHMENT_TEXTURE_LAYER 8CD4 MAX_COLOR_ATTACHMENTS 8CDF FRAMEBUFFER_INCOMPLETE_MULTISAMPLE 8D56 MAX_SAMPLES 8D57 HALF_FLOAT 140B RG 8227 RG_INTEGER 8228 R8 8229 RG8 822B R16F 822D R32F 822E RG16F 822F RG32F 8230 R8I 8231 R8UI 8232 R16I 8233 R16UI 8234 R32I 8235 R32UI 8236 RG8I 8237 RG8UI 8238 RG16I 8239 RG16UI 823A RG32I 823B RG32UI 823C VERTEX_ARRAY_BINDING 85B5 R8_SNORM 8F94 RG8_SNORM 8F95 RGB8_SNORM 8F96 RGBA8_SNORM 8F97 SIGNED_NORMALIZED 8F9C COPY_READ_BUFFER 8F36 COPY_WRITE_BUFFER 8F37 COPY_READ_BUFFER_BINDING 8F36 COPY_WRITE_BUFFER_BINDING 8F37 UNIFORM_BUFFER 8A11 UNIFORM_BUFFER_BINDING 8A28 UNIFORM_BUFFER_START 8A29 UNIFORM_BUFFER_SIZE 8A2A MAX_VERTEX_UNIFORM_BLOCKS 8A2B MAX_FRAGMENT_UNIFORM_BLOCKS 8A2D MAX_COMBINED_UNIFORM_BLOCKS 8A2E MAX_UNIFORM_BUFFER_BINDINGS 8A2F MAX_UNIFORM_BLOCK_SIZE 8A30 MAX_COMBINED_VERTEX_UNIFORM_COMPONENTS 8A31 MAX_COMBINED_FRAGMENT_UNIFORM_COMPONENTS 8A33 UNIFORM_BUFFER_OFFSET_ALIGNMENT 8A34 ACTIVE_UNIFORM_BLOCKS 8A36 UNIFORM_TYPE 8A37 UNIFORM_SIZE 8A38 UNIFORM_BLOCK_INDEX 8A3A UNIFORM_OFFSET 8A3B UNIFORM_ARRAY_STRIDE 8A3C UNIFORM_MATRIX_STRIDE 8A3D UNIFORM_IS_ROW_MAJOR 8A3E UNIFORM_BLOCK_BINDING 8A3F UNIFORM_BLOCK_DATA_SIZE 8A40 UNIFORM_BLOCK_ACTIVE_UNIFORMS 8A42 UNIFORM_BLOCK_ACTIVE_UNIFORM_INDICES 8A43 UNIFORM_BLOCK_REFERENCED_BY_VERTEX_SHADER 8A44 UNIFORM_BLOCK_REFERENCED_BY_FRAGMENT_SHADER 8A46 INVALID_INDEX FFFFFFFF MAX_VERTEX_OUTPUT_COMPONENTS 9122 MAX_FRAGMENT_INPUT_COMPONENTS 9125 MAX_SERVER_WAIT_TIMEOUT 9111 OBJECT_TYPE 9112 SYNC_CONDITION 9113 SYNC_STATUS 9114 SYNC_FLAGS 9115 SYNC_FENCE 9116 SYNC_GPU_COMMANDS_COMPLETE 9117 UNSIGNALED 9118 SIGNALED 9119 ALREADY_SIGNALED 911A TIMEOUT_EXPIRED 911B CONDITION_SATISFIED 911C WAIT_FAILED 911D SYNC_FLUSH_COMMANDS_BIT 1 VERTEX_ATTRIB_ARRAY_DIVISOR 88FE ANY_SAMPLES_PASSED 8C2F ANY_SAMPLES_PASSED_CONSERVATIVE 8D6A SAMPLER_BINDING 8919 RGB10_A2UI 906F INT_2_10_10_10_REV 8D9F TRANSFORM_FEEDBACK 8E22 TRANSFORM_FEEDBACK_PAUSED 8E23 TRANSFORM_FEEDBACK_ACTIVE 8E24 TRANSFORM_FEEDBACK_BINDING 8E25 TEXTURE_IMMUTABLE_FORMAT 912F MAX_ELEMENT_INDEX 8D6B TEXTURE_IMMUTABLE_LEVELS 82DF";
/// Extensions: name, versions, constants, methods (with the name they have
/// in version 2).
static EXTENSIONS: &[(&str, u8, &str, &str)] = &[
    ("OES_element_index_uint", 1, "", ""),
    ("OES_standard_derivatives", 1, "FRAGMENT_SHADER_DERIVATIVE_HINT_OES 8B8B", ""),
    ("OES_vertex_array_object", 1, "VERTEX_ARRAY_BINDING_OES 85B5", "createVertexArray deleteVertexArray isVertexArray bindVertexArray OES"),
    ("OES_texture_float", 1, "", ""),
    ("OES_texture_float_linear", 3, "", ""),
    ("OES_texture_half_float", 1, "HALF_FLOAT_OES 8D61", ""),
    ("OES_texture_half_float_linear", 3, "", ""),
    ("ANGLE_instanced_arrays", 1, "VERTEX_ATTRIB_ARRAY_DIVISOR_ANGLE 88FE", "drawArraysInstanced drawElementsInstanced vertexAttribDivisor ANGLE"),
    ("EXT_blend_minmax", 1, "MIN_EXT 8007 MAX_EXT 8008", ""),
    ("EXT_frag_depth", 1, "", ""),
    ("EXT_shader_texture_lod", 1, "", ""),
    ("EXT_sRGB", 1, "SRGB_EXT 8C40 SRGB_ALPHA_EXT 8C42 SRGB8_ALPHA8_EXT 8C43 FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING_EXT 8210", ""),
    ("EXT_color_buffer_half_float", 3, "RGBA16F_EXT 881A RGB16F_EXT 881B FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE_EXT 8211 UNSIGNED_NORMALIZED_EXT 8C17", ""),
    ("EXT_color_buffer_float", 2, "", ""),
    ("EXT_float_blend", 3, "", ""),
    ("WEBGL_color_buffer_float", 1, "RGBA32F_EXT 8814 FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE_EXT 8211 UNSIGNED_NORMALIZED_EXT 8C17", ""),
    ("WEBGL_depth_texture", 1, "UNSIGNED_INT_24_8_WEBGL 84FA", ""),
    ("WEBGL_draw_buffers", 1, "MAX_COLOR_ATTACHMENTS_WEBGL 8CDF MAX_DRAW_BUFFERS_WEBGL 8824 COLOR_ATTACHMENT0_WEBGL 8CE0 COLOR_ATTACHMENT1_WEBGL 8CE1 COLOR_ATTACHMENT2_WEBGL 8CE2 COLOR_ATTACHMENT3_WEBGL 8CE3 COLOR_ATTACHMENT4_WEBGL 8CE4 COLOR_ATTACHMENT5_WEBGL 8CE5 COLOR_ATTACHMENT6_WEBGL 8CE6 COLOR_ATTACHMENT7_WEBGL 8CE7 DRAW_BUFFER0_WEBGL 8825", "drawBuffers WEBGL"),
    ("WEBGL_lose_context", 3, "", "loseContext restoreContext "),
    ("WEBGL_debug_renderer_info", 3, "UNMASKED_VENDOR_WEBGL 9245 UNMASKED_RENDERER_WEBGL 9246", ""),
];
fn constants(vm: &mut Vm, o: Obj, s: &str) {
    let mut it = s.split(' ');
    while let (Some(n), Some(v)) = (it.next(), it.next()) {
        let k = vm.intern(n);
        vm.define(o, k, Value::num(u32::from_str_radix(v, 16).unwrap() as f64), E);
    }
}

// ---- arguments ----
fn gl<'a>(vm: &mut Vm, t: Value) -> Res<&'a mut Gl> {
    let i = this(vm, t, T_GL)?.id as Id;
    match pg().d.extra(i).gl.as_ref() {
        // One script runs at a time, and nothing keeps the reference.
        Some(g) => Ok(unsafe { &mut *g.as_ptr() }),
        None => vm.type_err("Illegal invocation"),
    }
}
fn int(vm: &mut Vm, x: &[Value], i: usize) -> Res<i32> {
    let v = arg(x, i);
    if v.is_undef() {
        return Ok(0);
    }
    // Enumerations go up to 2^32.
    Ok(vm.to_num(v)?.clamp(-2_147_483_648.0, 4_294_967_295.0) as i64 as i32)
}
fn en(vm: &mut Vm, x: &[Value], i: usize) -> Res<u32> {
    int(vm, x, i).map(|v| v as u32)
}
fn size(vm: &mut Vm, x: &[Value], i: usize) -> Res<usize> {
    let v = arg(x, i);
    Ok(if v.is_undef() { 0.0 } else { vm.to_num(v)? }.max(0.0) as usize)
}
/// The number of an object argument; 0 for null.
fn obj(vm: &mut Vm, g: &Gl, x: &[Value], i: usize) -> Res<u32> {
    let v = arg(x, i);
    if v.is_nullish() {
        return Ok(0);
    }
    if let Some(h) = v.to_obj().and_then(|o| o.host()) {
        if h.ty == T_GLOBJ {
            let id = h.id as u32;
            // Objects of other contexts are strangers here.
            return Ok(if g.wraps.get(&id).is_some_and(|w| w.to_obj() == v.to_obj()) { id } else { u32::MAX });
        }
    }
    let m = format!("parameter {} is not of the expected type.", i + 1);
    vm.type_err(&m)
}
fn wrapper(vm: &mut Vm, g: &mut Gl, name: &'static str, id: u32) -> Value {
    let p = proto(vm, name);
    let v = Value::obj(host(vm, p, T_GLOBJ, id as u64, None, None));
    g.wraps.insert(id, v);
    v
}
fn wrapped(g: &Gl, id: u32) -> Value {
    g.wraps.get(&id).copied().unwrap_or(Value::NULL)
}
/// The bytes of a buffer or view, in place.
fn raw<'a>(v: Value) -> Option<(&'a mut [u8], Option<js::object::Ty>)> {
    let o = v.to_obj()?;
    let (p, n, t) = match o.class {
        Class::ArrayBuffer => {
            let d = &mut o.buf().data;
            (d.as_mut_ptr(), d.len(), None)
        }
        Class::Typed | Class::DataView => {
            let n = o.typed_len()?;
            let (ty, b, off) = {
                let t = o.typed();
                (t.ty, t.buf, t.off)
            };
            let view = o.class == Class::DataView;
            let n = if view { n } else { n * ty.size() };
            (unsafe { b.buf().data.as_mut_ptr().add(off) }, n, (!view).then_some(ty))
        }
        _ => return None,
    };
    Some((unsafe { std::slice::from_raw_parts_mut(p, n) }, t))
}
/// Numbers of an array or typed array as words of the given kind.
fn words(vm: &mut Vm, v: Value, b: B) -> Res<Vec<u32>> {
    if let Some((d, Some(t))) = raw(v) {
        if t.size() == 4 && (t == js::object::Ty::F32) == (b == B::F) {
            return Ok(d.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect());
        }
    }
    let l = vm.list_from(v)?;
    let mut r = Vec::with_capacity(l.len());
    for v in l.iter() {
        let v = vm.to_num(*v)?;
        r.push(word(v, b));
    }
    Ok(r)
}
fn word(v: f64, b: B) -> u32 {
    match b {
        B::F => (v as f32).to_bits(),
        _ => v as i64 as u32,
    }
}
fn floats(vm: &mut Vm, v: &[f32]) -> Value {
    let b = v.iter().flat_map(|v| v.to_le_bytes()).collect();
    Value::obj(js::builtins::typed::new_typed(vm, js::object::Ty::F32, b))
}
fn ints(vm: &mut Vm, v: &[i32]) -> Value {
    let b = v.iter().flat_map(|v| v.to_le_bytes()).collect();
    Value::obj(js::builtins::typed::new_typed(vm, js::object::Ty::I32, b))
}
fn n(v: u32) -> Value {
    Value::num(v as f64)
}
fn dim_of(t: u32) -> Option<Dim> {
    Some(match t {
        0xDE1 => Dim::D2,
        0x8513 | 0x8515..=0x851A => Dim::Cube,
        0x806F => Dim::D3,
        0x8C1A => Dim::Array,
        _ => return None,
    })
}
fn type_enum(t: &Ty) -> u32 {
    match t {
        Ty::V(b, k) => {
            let k = *k as u32;
            match (b, k) {
                (B::F, 1) => 0x1406,
                (B::I, 1) => 0x1404,
                (B::U, 1) => 0x1405,
                (B::B, _) => 0x8B55 + k,
                (B::F, k) => 0x8B4E + k,
                (B::I, k) => 0x8B51 + k,
                (B::U, k) => 0x8DC4 + k,
            }
        }
        Ty::M(c, r) if c == r => 0x8B58 + *c as u32,
        Ty::M(c, r) => match (c, r) {
            (2, 3) => 0x8B65,
            (2, 4) => 0x8B66,
            (3, 2) => 0x8B67,
            (3, 4) => 0x8B68,
            (4, 2) => 0x8B69,
            _ => 0x8B6A,
        },
        Ty::S(s) => match (s.of, s.shadow) {
            (B::F, false) => [0x8B5E, 0x8B60, 0x8B5F, 0x8DC1][s.dim as usize],
            (B::F, true) => [0x8B62, 0x8DC5, 0, 0x8DC4][s.dim as usize],
            (B::I, _) => [0x8DCA, 0x8DCC, 0x8DCB, 0x8DCF][s.dim as usize],
            _ => [0x8DD2, 0x8DD4, 0x8DD3, 0x8DD7][s.dim as usize],
        },
        _ => 0,
    }
}

// ---- contexts ----
pub fn context(vm: &mut Vm, i: Id, t: Value, kind: &str, o: Value) -> Res {
    let v2 = kind == "webgl2";
    let p = pg();
    if let Some(g) = p.d.ex(i).and_then(|x| x.gl.as_ref()) {
        if g.borrow().v2 != v2 {
            return NULL;
        }
    } else {
        if p.d.ex(i).is_some_and(|x| x.canvas.is_some()) || js::jit::isa().is_none() {
            return NULL;
        }
        let mut flag = |k: &str, d: bool| -> Res<bool> {
            let v = opt(vm, o, k)?;
            Ok(if v.is_undef() { d } else { v.truthy() })
        };
        let opts = Options {
            alpha: flag("alpha", true)?,
            depth: flag("depth", true)?,
            stencil: flag("stencil", false)?,
            premultiplied: flag("premultipliedAlpha", true)?,
            preserve: flag("preserveDrawingBuffer", false)?,
        };
        let p = pg();
        let (w, h) = crate::elem::canvas_size(&p.d, i);
        p.d.extra(i).gl = Some(Box::new(std::cell::RefCell::new(Gl::new(i as u64, w, h, v2, opts))));
    }
    Ok(crate::elem::once(vm, t.as_obj(), "\u{1}gl", |vm| {
        let p = proto(vm, if v2 { "WebGL2RenderingContext" } else { "WebGLRenderingContext" });
        let c = host(vm, p, T_GL, i as u64, None, None);
        put(vm, c, "canvas", t);
        c
    }))
}
type Api = &'static [(&'static str, u16, NativeFn)];
pub fn setup(vm: &mut Vm, name: &str, o: Obj, c: Obj) {
    if !name.starts_with("WebGL") || !name.ends_with("RenderingContext") {
        return;
    }
    let v2 = name.starts_with("WebGL2");
    for o in [o, c] {
        constants(vm, o, NAMES);
        for (n, base, count) in [("COLOR_ATTACHMENT", 0x8CE0, 16), ("DRAW_BUFFER", 0x8825, 16), ("TEXTURE", 0x84C0, 32)]
        {
            for i in 0..count {
                if n != "TEXTURE" && (!v2 || i == 0) {
                    continue;
                }
                let k = vm.intern(&format!("{n}{i}"));
                vm.define(o, k, Value::int(base + i), E);
            }
        }
        if v2 {
            constants(vm, o, NAMES2);
        }
    }
    for (n, l, f) in METHODS {
        vm.method(o, n, *l, *f);
    }
    if v2 {
        for (n, l, f) in METHODS2 {
            if !matches!(*n, "loseContext" | "restoreContext") {
                vm.method(o, n, *l, *f);
            }
        }
    }
    get(vm, o, "drawingBufferWidth", |vm, t, _| Ok(Value::int(gl(vm, t)?.size().0 as i32)));
    get(vm, o, "drawingBufferHeight", |vm, t, _| Ok(Value::int(gl(vm, t)?.size().1 as i32)));
    let k = vm.intern("drawingBufferColorSpace");
    let v = vm.str("srgb");
    vm.define(o, k, v, WEC);
}
macro_rules! api {
    ($($n:literal $l:literal |$vm:ident, $g:ident, $x:ident| $b:expr;)*) => {
        &[$(($n, $l, |$vm, t, $x| { let $g = gl($vm, t)?; $b })),*]
    };
}
macro_rules! create {
    ($vm:ident, $g:ident, $n:literal, $t:expr) => {{
        let i = $g.add($t);
        Ok(wrapper($vm, $g, $n, i))
    }};
}
macro_rules! is_kind {
    ($vm:ident, $g:ident, $x:ident, $k:ident) => {{
        let i = obj($vm, $g, $x, 0)?;
        Ok(Value::bool(matches!($g.things.get(&i), Some(Thing::$k(..)))))
    }};
}
fn delete(vm: &mut Vm, g: &mut Gl, x: &[Value]) -> Res {
    let i = obj(vm, g, x, 0)?;
    if i == 0 || !g.things.contains_key(&i) {
        return OK;
    }
    g.flush();
    // Programs in use live on until another is chosen.
    if g.program == i {
        return OK;
    }
    g.things.remove(&i);
    g.wraps.remove(&i);
    let free = |v: &mut u32| {
        if *v == i {
            *v = 0;
        }
    };
    [&mut g.vao, &mut g.array, &mut g.draw, &mut g.read, &mut g.render].into_iter().for_each(free);
    g.units.iter_mut().flatten().for_each(free);
    g.samplers.iter_mut().for_each(free);
    g.targets.values_mut().for_each(free);
    g.ubo.iter_mut().chain(&mut g.tfo).for_each(|b| free(&mut b.0));
    let v = g.vao();
    free(&mut v.index);
    v.p.iter_mut().for_each(|p| free(&mut p.buffer));
    for f in [g.draw, g.read] {
        if let Some(f) = g.frame_mut(f) {
            for a in f.color.iter_mut().chain([&mut f.depth, &mut f.stencil]) {
                if a.is_some_and(|a| a.id == i) {
                    *a = None;
                }
            }
        }
    }
    OK
}
impl Gl {
    fn bound(&mut self, t: u32) -> u32 {
        match t {
            0x8892 => self.array,
            0x8893 => self.vao().index,
            _ => self.targets.get(&t).copied().unwrap_or(0),
        }
    }
    fn bound_texture(&mut self, t: u32) -> Option<&mut Texture> {
        let d = dim_of(t)?;
        let i = self.units[self.unit][d as usize];
        self.texture_mut(i)
    }
    fn uniform(&mut self, p: u32, i: usize) -> Option<(usize, usize, usize, Ty)> {
        let p = self.prog(p)?;
        let (u, e) = *p.places.get(i)?;
        let u = &p.linked.as_ref()?.uniforms[u];
        Some((u.at + e * u.words, u.count - e, u.words, u.ty.clone()))
    }
    fn scratch_pixels<'a>(&self, unpack: bool) -> Option<&'a mut [u8]> {
        let b = *self.targets.get(if unpack { &0x88EC } else { &0x88EB })?;
        let b = self.buffer(b)?;
        Some(unsafe { std::slice::from_raw_parts_mut(b.data.as_ptr() as *mut u8, b.data.len()) })
    }
    /// The level and layer that is read from, with its first pixel.
    fn source(&mut self, depth: bool) -> Option<(&Level, usize)> {
        if self.read == 0 {
            if self.read_buffer == 0 {
                return None;
            }
            return Some((if depth { &self.deep } else { &self.color }, 0));
        }
        let f = self.frame_of(self.read)?;
        let a = if depth {
            f.depth.or(f.stencil)?
        } else {
            f.color.get(f.read.wrapping_sub(0x8CE0) as usize)?.as_ref().copied()?
        };
        let l = self.level_of(&a)?;
        Some((l, a.layer * l.w * l.h))
    }
}
/// Sets a uniform from its words.
fn set(vm: &mut Vm, g: &mut Gl, loc: Value, v: &[u32], b: B, comps: usize, mat: bool) -> Res {
    if loc.is_nullish() {
        return OK;
    }
    let h = this(vm, loc, T_GLLOC)?;
    let (p, i) = ((h.id >> 32) as u32, h.id as u32 as usize);
    if p != g.program {
        g.fail(OPERATION);
        return OK;
    }
    let Some((at, left, words, ty)) = g.uniform(p, i) else {
        g.fail(OPERATION);
        return OK;
    };
    let ok = words == comps
        && match &ty {
            Ty::S(_) => b == B::I,
            Ty::M(..) => mat,
            Ty::V(B::B, _) => !mat,
            Ty::V(k, _) => *k == b && !mat,
            _ => false,
        };
    if !ok {
        g.fail(OPERATION);
        return OK;
    }
    if v.is_empty() || v.len() % comps != 0 || v.len() > comps && left == 1 && v.len() / comps > 1 {
        g.fail(if v.len() % comps != 0 || v.is_empty() { VALUE } else { OPERATION });
        return OK;
    }
    if matches!(ty, Ty::S(_)) && v.iter().any(|v| *v as usize >= UNITS) {
        g.fail(VALUE);
        return OK;
    }
    let k = v.len().min(left * words);
    let Some(l) = g.prog_mut(p).and_then(|p| p.linked.as_mut()) else { return OK };
    if l.data[at..at + k] == v[..k] && ty.base() != B::B {
        return OK;
    }
    let d = &mut Rc::make_mut(&mut l.data)[at..at + k];
    if let Ty::V(B::B, _) = ty {
        for (d, v) in d.iter_mut().zip(v) {
            let zero = *v == 0 || b == B::F && f32::from_bits(*v) == 0.0;
            *d = if zero { 0 } else { !0 };
        }
    } else {
        d.copy_from_slice(&v[..k]);
    }
    OK
}
fn scalars(vm: &mut Vm, g: &mut Gl, x: &[Value], b: B, k: usize) -> Res {
    let mut v = [0; 4];
    for (i, v) in v.iter_mut().enumerate().take(k) {
        let a = arg(x, i + 1);
        *v = word(vm.to_num(a)?, b);
    }
    set(vm, g, arg(x, 0), &v[..k], b, k, false)
}
fn vector(vm: &mut Vm, g: &mut Gl, x: &[Value], b: B, k: usize) -> Res {
    if arg(x, 0).is_nullish() {
        return OK;
    }
    let v = words(vm, arg(x, 1), b)?;
    let (s, e) = (size(vm, x, 2)?, size(vm, x, 3)?);
    let e = if e == 0 { v.len() } else { (s + e).min(v.len()) };
    set(vm, g, arg(x, 0), v.get(s..e).unwrap_or(&[]), b, k, false)
}
fn matrix(vm: &mut Vm, g: &mut Gl, x: &[Value], c: usize, r: usize) -> Res {
    if arg(x, 0).is_nullish() {
        return OK;
    }
    let v = words(vm, arg(x, 2), B::F)?;
    let (s, e) = (size(vm, x, 3)?, size(vm, x, 4)?);
    let e = if e == 0 { v.len() } else { (s + e).min(v.len()) };
    let v = v.get(s..e).unwrap_or(&[]);
    if arg(x, 1).truthy() {
        if !g.v2 {
            g.fail(VALUE);
            return OK;
        }
        let v: Vec<u32> = v.chunks_exact(c * r).flat_map(|m| (0..c * r).map(move |i| m[i % r * c + i / r])).collect();
        return set(vm, g, arg(x, 0), &v, B::F, c * r, true);
    }
    set(vm, g, arg(x, 0), v, B::F, c * r, true)
}
fn attribute(vm: &mut Vm, g: &mut Gl, x: &[Value], b: B, k: usize, list: bool) -> Res {
    let i = size(vm, x, 0)?;
    if i >= 16 {
        g.fail(VALUE);
        return OK;
    }
    let one = if b == B::F { 1f32.to_bits() } else { 1 };
    let mut v = [0, 0, 0, one];
    if list {
        let l = words(vm, arg(x, 1), b)?;
        if l.len() < k {
            g.fail(VALUE);
            return OK;
        }
        v[..k].copy_from_slice(&l[..k]);
    } else {
        for j in 0..k {
            let a = arg(x, j + 1);
            v[j] = word(vm.to_num(a)?, b);
        }
    }
    (g.values[i], g.int_values[i]) = (v, b != B::F);
    OK
}
fn enable(g: &mut Gl, c: u32, on: bool) -> Res {
    match c {
        0xB44 => g.culling = on,
        0xBE2 => g.s.blend = on,
        0xB90 => g.s.stencil = on,
        0xB71 => g.s.depth = on,
        0xC11 => g.scissor = on.then_some(g.scissor_box),
        0x8037 => g.offset_on = on,
        0xBD0 | 0x809E | 0x80A0 => {}
        0x8C89 if g.v2 => {}
        _ => {
            g.fail(ENUM);
            return OK;
        }
    }
    g.caps.insert(c, on);
    OK
}

// ---- pictures ----
/// The pixels an image, canvas, video or ImageData offers, as RGBA bytes.
fn picture(vm: &mut Vm, g: &Gl, v: Value) -> Res<Option<(usize, usize, Vec<u8>, bool)>> {
    let Some(o) = v.to_obj() else { return Ok(None) };
    if o.host().is_none() {
        // ImageData.
        let (d, w, h) = (vm.get_str(o, "data")?, vm.get_str(o, "width")?, vm.get_str(o, "height")?);
        let (w, h) = (vm.to_num(w)? as usize, vm.to_num(h)? as usize);
        return match raw(d) {
            Some((d, _)) if d.len() == w * h * 4 => Ok(Some((w, h, d.to_vec(), g.unpack.premul))),
            _ => vm.type_err("Overload resolution failed."),
        };
    }
    let Some(b) = crate::canvas::source(vm, v)? else { return Ok(None) };
    let mut px = Vec::with_capacity(b.px.len() * 4);
    if g.unpack.premul {
        b.px.iter().for_each(|p| px.extend(p.to_le_bytes()));
    } else {
        crate::image::straight(&b.px, &mut px);
    }
    Ok(Some((b.w as usize, b.h as usize, px, false)))
}
/// Keeps the channels of RGBA bytes that a format has.
fn repack(v: Vec<u8>, fmt: u32) -> Vec<u8> {
    let k: &[usize] = match fmt {
        0x1906 => &[3],
        0x1909 | 0x1903 | 0x8D94 => &[0],
        0x190A => &[0, 3],
        0x8227 | 0x8228 => &[0, 1],
        0x1907 | 0x8D98 => &[0, 1, 2],
        _ => return v,
    };
    v.chunks_exact(4).flat_map(|c| k.iter().map(move |k| c[*k])).collect()
}
struct Put {
    target: u32,
    level: usize,
    /// None replaces the level.
    at: Option<(usize, usize, usize)>,
    internal: u32,
    size: (usize, usize, usize),
    fmt: u32,
    ty: u32,
}
fn put_pixels(g: &mut Gl, p: Put, data: Option<&[u8]>, up: Unpack) {
    g.flush();
    let max = if matches!(dim_of(p.target), Some(Dim::D3 | Dim::Array)) { 2048 } else { 8192 };
    let (w, h, d) = p.size;
    if w > max || h > max || d > 2048 || p.level > 14 {
        return g.fail(VALUE);
    }
    let Some(px) = pixel_size(p.fmt, p.ty) else { return g.fail(ENUM) };
    if data.is_some_and(|d| d.len() < up.need(p.size, px)) {
        return g.fail(OPERATION);
    }
    let Some(dim) = dim_of(p.target) else { return g.fail(ENUM) };
    let face = if dim == Dim::Cube { (p.target - 0x8515) as usize } else { 0 };
    let Some(t) = g.bound_texture(p.target) else { return g.fail(OPERATION) };
    let at = match p.at {
        Some((x, y, z)) => {
            let ok = t
                .level(p.level)
                .as_ref()
                .is_some_and(|l| x + w <= l.w && y + h <= l.h && z + d <= if dim == Dim::Cube { 1 } else { l.d });
            if !ok {
                let e = if t.level(p.level).is_none() { OPERATION } else { VALUE };
                return g.fail(e);
            }
            (x, y, z + face)
        }
        None => {
            if t.fixed.is_some() {
                return g.fail(OPERATION);
            }
            let Some(f) = format(p.internal, p.ty) else { return g.fail(VALUE) };
            let layers = if dim == Dim::Cube { 6 } else { d };
            let same = dim == Dim::Cube && t.level(p.level).as_ref().is_some_and(|l| (l.w, l.h, l.f) == (w, h, f));
            if !same {
                *t.level(p.level) = Some(Level::new(w, h, layers, f));
                t.faces[p.level] = 0;
            }
            t.faces[p.level] |= 1 << face;
            (0, 0, face)
        }
    };
    let l = t.levels[p.level].as_mut().unwrap();
    if let Some(b) = data.filter(|_| w * h * d > 0) {
        upload(l, (at, p.size), p.fmt, p.ty, b, &up);
    }
}
/// The `texImage` family. `sub` keeps the size, `deep` has a third dimension.
fn image(vm: &mut Vm, g: &mut Gl, x: &[Value], sub: bool, deep: bool) -> Res {
    let (target, level) = (en(vm, x, 0)?, size(vm, x, 1)?);
    let mut p = Put { target, level, at: None, internal: 0, size: (0, 0, 1), fmt: 0, ty: 0 };
    let mut i = 2;
    let mut next = |vm: &mut Vm| {
        i += 1;
        int(vm, x, i - 1)
    };
    let mut neg = false;
    let mut see = |v: i32| {
        neg |= v < 0;
        v.max(0) as usize
    };
    let short = !deep && x.len() == if sub { 7 } else { 6 };
    if sub {
        p.at = Some((see(next(vm)?), see(next(vm)?), if deep { see(next(vm)?) } else { 0 }));
    } else {
        p.internal = next(vm)? as u32;
    }
    if !short {
        p.size = (see(next(vm)?), see(next(vm)?), if deep { see(next(vm)?) } else { 1 });
        if !sub && next(vm)? != 0 {
            neg = true;
        }
    }
    (p.fmt, p.ty) = (next(vm)? as u32, next(vm)? as u32);
    if neg {
        g.fail(VALUE);
        return OK;
    }
    let v = arg(x, i);
    let mut up = g.unpack;
    if let Some((d, t)) = raw(v) {
        let s = size(vm, x, i + 1)? * t.map_or(1, |t| t.size());
        put_pixels(g, p, Some(d.get(s..).unwrap_or(&[])), up);
        return OK;
    }
    if v.is_nullish() {
        put_pixels(g, p, None, up);
        return OK;
    }
    if v.to_obj().is_none() {
        // A place in the bound pixel buffer.
        let s = size(vm, x, i)?;
        match g.scratch_pixels(true) {
            Some(b) => put_pixels(g, p, Some(b.get(s..).unwrap_or(&[])), up),
            None => g.fail(OPERATION),
        }
        return OK;
    }
    let Some((w, h, d, premul)) = picture(vm, g, v)? else { return OK };
    if short {
        p.size = (w, h, 1);
    }
    up.premul = premul;
    (up.align, up.row, up.height, up.skip) = (1, w, h / p.size.2.max(1), (0, 0, 0));
    if p.size.0 > w || p.size.1 * p.size.2 > h {
        g.fail(VALUE);
        return OK;
    }
    // Other types than bytes only matter for how the page stores them.
    let ty = p.ty;
    p.internal = if !sub && matches!(ty, 0x1406 | 0x140B | 0x8D61) && p.internal < 0x2000 {
        if p.internal == 0x1907 {
            0x881B
        } else {
            0x881A
        }
    } else {
        p.internal
    };
    p.ty = 0x1401;
    let d = repack(d, p.fmt);
    put_pixels(g, p, Some(&d), up);
    OK
}
fn storage(vm: &mut Vm, g: &mut Gl, x: &[Value], deep: bool) -> Res {
    let (target, levels, f) = (en(vm, x, 0)?, size(vm, x, 1)?, en(vm, x, 2)?);
    let (w, h, d) = (size(vm, x, 3)?, size(vm, x, 4)?, if deep { size(vm, x, 5)? } else { 1 });
    g.flush();
    let Some(f) = format(f, 0) else {
        g.fail(ENUM);
        return OK;
    };
    let dim = dim_of(target);
    if w == 0 || h == 0 || d == 0 || levels == 0 || w.max(h) > 8192 || d > 2048 || levels > 14 {
        g.fail(VALUE);
        return OK;
    }
    let Some(t) = g.bound_texture(target).filter(|t| t.fixed.is_none()) else {
        g.fail(OPERATION);
        return OK;
    };
    t.levels.clear();
    for k in 0..levels {
        let z = match dim {
            Some(Dim::Cube) => 6,
            Some(Dim::D3) => (d >> k).max(1),
            _ => d,
        };
        t.levels.push(Some(Level::new((w >> k).max(1), (h >> k).max(1), z, f)));
    }
    t.faces = vec![63; levels];
    t.fixed = Some(levels);
    OK
}
fn parameter(vm: &mut Vm, g: &mut Gl, x: &[Value], sampler: bool) -> Res {
    let (k, v) = (en(vm, x, 1)?, vm.to_num(arg(x, 2))?);
    let e = v as i64 as u32;
    let i = if sampler { obj(vm, g, x, 0)? } else { 0 };
    let t = en(vm, x, 0).unwrap_or(0);
    // The settings are part of what was drawn already.
    let s = if sampler {
        g.sampler_mut(i)
    } else {
        g.bound_texture(t).map(|t| {
            match k {
                0x813C => t.base = e as usize,
                0x813D => t.max = e as usize,
                _ => {}
            }
            &mut t.s
        })
    };
    let Some(s) = s else {
        g.fail(OPERATION);
        return OK;
    };
    match k {
        0x2800 => s.mag = e,
        0x2801 => s.min = e,
        0x2802 | 0x2803 => s.wrap[k as usize - 0x2802] = e,
        0x8072 => s.wrap[2] = e,
        0x813A => s.lod.0 = v as f32,
        0x813B => s.lod.1 = v as f32,
        0x884C => s.mode = e,
        0x884D => s.func = e,
        0x813C | 0x813D => {}
        _ => g.fail(ENUM),
    }
    OK
}
fn get_parameter(vm: &mut Vm, g: &mut Gl, x: &[Value], sampler: bool) -> Res {
    let k = en(vm, x, 1)?;
    let (s, base, max, fixed) = if sampler {
        let i = obj(vm, g, x, 0)?;
        (g.sampler(i).copied(), 0, 0, None)
    } else {
        let t = en(vm, x, 0)?;
        match g.bound_texture(t) {
            Some(t) => (Some(t.s), t.base, t.max, t.fixed),
            None => (None, 0, 0, None),
        }
    };
    let Some(s) = s else { return NULL };
    Ok(match k {
        0x2800 => n(s.mag),
        0x2801 => n(s.min),
        0x2802 | 0x2803 => n(s.wrap[k as usize - 0x2802]),
        0x8072 => n(s.wrap[2]),
        0x813A => Value::num(s.lod.0 as f64),
        0x813B => Value::num(s.lod.1 as f64),
        0x884C => n(s.mode),
        0x884D => n(s.func),
        0x813C => n(base as u32),
        0x813D => n(max as u32),
        0x912F => Value::bool(fixed.is_some()),
        0x82DF => n(fixed.unwrap_or(0) as u32),
        _ => {
            g.fail(ENUM);
            Value::NULL
        }
    })
}
/// Copies from the read buffer into a texture.
fn copy(vm: &mut Vm, g: &mut Gl, x: &[Value], sub: bool, deep: bool) -> Res {
    let (target, level) = (en(vm, x, 0)?, size(vm, x, 1)?);
    g.flush();
    let (at, sx, sy, w, h, internal);
    if sub {
        let k = deep as usize;
        at = Some((size(vm, x, 2)?, size(vm, x, 3)?, if deep { size(vm, x, 4)? } else { 0 }));
        (sx, sy) = (int(vm, x, 4 + k)?, int(vm, x, 5 + k)?);
        (w, h) = (size(vm, x, 6 + k)?, size(vm, x, 7 + k)?);
        internal = 0;
    } else {
        internal = en(vm, x, 2)?;
        at = None;
        (sx, sy) = (int(vm, x, 3)?, int(vm, x, 4)?);
        (w, h) = (size(vm, x, 5)?, size(vm, x, 6)?);
    }
    if g.status(g.read) != 0x8CD5 {
        g.fail(FRAMEBUFFER);
        return OK;
    }
    let depth = matches!(internal, 0x1902 | 0x81A5 | 0x81A6 | 0x84F9 | 0x88F0);
    let Some((l, o)) = g.source(depth) else {
        g.fail(OPERATION);
        return OK;
    };
    let mut px = vec![[0.0f32; 4]; w * h];
    for y in 0..h {
        for x in 0..w {
            let (a, b) = (sx + x as i32, sy + y as i32);
            if a >= 0 && b >= 0 && (a as usize) < l.w && (b as usize) < l.h {
                px[y * w + x] = l.data.get(o + b as usize * l.w + a as usize);
            }
        }
    }
    let float = l.f.store == Store::F32;
    let p = Put { target, level, at, internal, size: (w, h, 1), fmt: 0x1908, ty: if float { 0x1406 } else { 0x1401 } };
    put_pixels(g, p, None, g.unpack);
    if g.error != 0 {
        return OK;
    }
    let face = if dim_of(target) == Some(Dim::Cube) { (target - 0x8515) as usize } else { 0 };
    let Some(l) = g.bound_texture(target).and_then(|t| t.levels[level].as_mut()) else { return OK };
    let (x0, y0, z0) = at.unwrap_or((0, 0, 0));
    for y in 0..h {
        for x in 0..w {
            let mut c = px[y * w + x];
            match l.f.id {
                0x1906 => c = [0.0, 0.0, 0.0, c[3]],
                0x1909 => c = [c[0], c[0], c[0], 1.0],
                0x190A => c = [c[0], c[0], c[0], c[3]],
                _ => {
                    for k in 0..4 {
                        if l.f.mask >> k & 1 == 0 {
                            c[k] = (k == 3) as u8 as f32;
                        }
                    }
                }
            }
            let i = ((z0 + face) * l.h + y0 + y) * l.w + x0 + x;
            l.data.set(i, c);
        }
    }
    OK
}
fn read_pixels(vm: &mut Vm, g: &mut Gl, x: &[Value]) -> Res {
    let (x0, y0) = (int(vm, x, 0)?, int(vm, x, 1)?);
    let (w, h) = (int(vm, x, 2)?, int(vm, x, 3)?);
    let (fmt, ty) = (en(vm, x, 4)?, en(vm, x, 5)?);
    g.flush();
    if g.status(g.read) != 0x8CD5 {
        g.fail(FRAMEBUFFER);
        return OK;
    }
    if w < 0 || h < 0 {
        g.fail(VALUE);
        return OK;
    }
    let Some(px) = pixel_size(fmt, ty) else {
        g.fail(ENUM);
        return OK;
    };
    let (w, h) = (w as usize, h as usize);
    let v = arg(x, 6);
    let out = match raw(v) {
        Some((d, t)) => {
            let s = size(vm, x, 7)? * t.map_or(1, |t| t.size());
            d.get_mut(s..)
        }
        None if v.is_nullish() => {
            g.fail(VALUE);
            return OK;
        }
        None => {
            let s = size(vm, x, 6)?;
            g.scratch_pixels(false).and_then(|d| d.get_mut(s..))
        }
    };
    let pack = g.pack;
    let Some(out) = out.filter(|o| o.len() >= pack.need((w, h, 1), px)) else {
        g.fail(OPERATION);
        return OK;
    };
    let stride = pack.stride(w, px);
    let Some((l, o)) = g.source(fmt == 0x1902) else {
        g.fail(OPERATION);
        return OK;
    };
    let mut row = vec![];
    for y in 0..h {
        let b = y0 as i64 + y as i64;
        if b < 0 || b >= l.h as i64 {
            continue;
        }
        let from = (-x0).max(0) as usize;
        let to = (l.w as i64 - x0 as i64).clamp(0, w as i64) as usize;
        if from >= to {
            continue;
        }
        row.clear();
        let base = o as i64 + b * l.w as i64 + x0 as i64;
        for x in from..to {
            let i = (base + x as i64) as usize;
            match &l.data {
                Data::U8(v) if fmt == 0x1908 && ty == 0x1401 => row.extend(v[i].to_le_bytes()),
                Data::I32(v) => encode(v[i].map(|v| v as f32), v[i], fmt, ty, &mut row),
                d => encode(d.get(i), [0; 4], fmt, ty, &mut row),
            }
        }
        let at = (y + pack.skip.1) * stride + (from + pack.skip.0) * px;
        out[at..at + row.len()].copy_from_slice(&row);
    }
    OK
}
fn blit(vm: &mut Vm, g: &mut Gl, x: &[Value]) -> Res {
    let mut r = [0i32; 8];
    for (i, r) in r.iter_mut().enumerate() {
        *r = int(vm, x, i)?;
    }
    let (mask, filter) = (en(vm, x, 8)?, en(vm, x, 9)?);
    g.flush();
    if g.status(g.read) != 0x8CD5 || g.status(g.draw) != 0x8CD5 {
        g.fail(FRAMEBUFFER);
        return OK;
    }
    g.touch();
    let t = g.target();
    let area = g.area(t.w, t.h);
    let [sx0, sy0, sx1, sy1, dx0, dy0, dx1, dy1] = r;
    if dx0 == dx1 || dy0 == dy1 {
        return OK;
    }
    let (kx, ky) = ((sx1 - sx0) as f32 / (dx1 - dx0) as f32, (sy1 - sy0) as f32 / (dy1 - dy0) as f32);
    let (x0, x1) = (dx0.min(dx1).max(area[0]), dx0.max(dx1).min(area[2]));
    let (y0, y1) = (dy0.min(dy1).max(area[1]), dy0.max(dy1).min(area[3]));
    let smooth = filter == 0x2601 && (kx.abs() != 1.0 || ky.abs() != 1.0);
    let mut out: Vec<(usize, [f32; 4])> = vec![];
    for depth in [false, true] {
        if mask & if depth { 0x500 } else { 0x4000 } == 0 {
            continue;
        }
        let Some((l, o)) = g.source(depth) else { continue };
        let bits = l.f.store == Store::I32;
        out.clear();
        for y in y0..y1 {
            for x in x0..x1 {
                let (u, v) =
                    (sx0 as f32 + (x - dx0) as f32 * kx + 0.5 * kx, sy0 as f32 + (y - dy0) as f32 * ky + 0.5 * ky);
                if u < 0.0 || v < 0.0 || u >= l.w as f32 || v >= l.h as f32 {
                    continue;
                }
                let at = |x: i32, y: i32| {
                    let i = y.clamp(0, l.h as i32 - 1) as usize * l.w + x.clamp(0, l.w as i32 - 1) as usize + o;
                    match &l.data {
                        Data::I32(v) => v[i].map(f32::from_bits),
                        d => d.get(i),
                    }
                };
                let c = if smooth && !depth && !bits {
                    let (u, v) = (u - 0.5, v - 0.5);
                    let (a, b) = (u.floor(), v.floor());
                    let (p, q) = (u - a, v - b);
                    let (a, b) = (a as i32, b as i32);
                    let (c, d, e, f) = (at(a, b), at(a + 1, b), at(a, b + 1), at(a + 1, b + 1));
                    std::array::from_fn(|i| {
                        (c[i] * (1.0 - p) + d[i] * p) * (1.0 - q) + (e[i] * (1.0 - p) + f[i] * p) * q
                    })
                } else {
                    at(u.floor() as i32, v.floor() as i32)
                };
                out.push((y as usize * t.w + x as usize, c));
            }
        }
        if depth {
            if mask & 0x100 != 0 && !t.depth.is_null() {
                out.iter().for_each(|(i, c)| unsafe { *t.depth.add(*i) = c[0] });
            }
            continue;
        }
        for p in t.colors.iter().flatten() {
            for (i, c) in &out {
                let mut c = *c;
                if p.f.mask & 8 == 0 && !bits {
                    c[3] = 1.0;
                }
                unsafe {
                    match p.f.store {
                        Store::U8 => *(p.at as *mut u32).add(*i) = (F4::new(c) * F4::all(255.0)).pack(),
                        Store::Depth => {}
                        _ => *(p.at as *mut [f32; 4]).add(*i) = c,
                    }
                }
            }
        }
    }
    OK
}

// ---- drawing and buffers ----
fn draw(vm: &mut Vm, g: &mut Gl, x: &[Value], indexed: bool, times: usize) -> Res {
    let mode = en(vm, x, 0)?;
    let (a, b) = (int(vm, x, 1)?, int(vm, x, 2)?);
    if a < 0 || b < 0 && !indexed {
        g.fail(VALUE);
        return OK;
    }
    if indexed {
        let at = size(vm, x, 3)?;
        g.draw(mode, 0, a as usize, Some((b as u32, at)), times);
    } else {
        g.draw(mode, a as usize, b as usize, None, times);
    }
    OK
}
fn bind_buffer(g: &mut Gl, t: u32, i: u32) {
    let index = t == 0x8893;
    if i != 0 {
        let Some(b) = g.buffer_mut(i) else { return g.fail(OPERATION) };
        if b.index.is_some_and(|x| x != index) && !matches!(t, 0x8F36 | 0x8F37) {
            return g.fail(OPERATION);
        }
        if !matches!(t, 0x8F36 | 0x8F37) {
            b.index = Some(index);
        }
    }
    match t {
        0x8892 => g.array = i,
        0x8893 => g.vao().index = i,
        0x8F36 | 0x8F37 | 0x88EB | 0x88EC | 0x8C8E | 0x8A11 if g.v2 => {
            g.targets.insert(t, i);
        }
        _ => g.fail(ENUM),
    }
}
fn buffer_data(vm: &mut Vm, g: &mut Gl, x: &[Value], sub: bool) -> Res {
    let t = en(vm, x, 0)?;
    let i = g.bound(t);
    let v = arg(x, if sub { 2 } else { 1 });
    let bytes = match raw(v) {
        Some((d, ty)) => {
            let z = ty.map_or(1, |t| t.size());
            let (s, l) = (size(vm, x, 3)? * z, size(vm, x, 4)? * z);
            let e = if l == 0 { d.len() } else { s + l };
            match d.get(s..e) {
                Some(d) => Some(&*d),
                None => {
                    g.fail(VALUE);
                    return OK;
                }
            }
        }
        None => None,
    };
    let at = if sub { size(vm, x, 1)? } else { 0 };
    let usage = en(vm, x, 2).unwrap_or(0);
    let len = if bytes.is_none() && !sub { size(vm, x, 1)? } else { 0 };
    if len > 1 << 30 {
        g.fail(0x505);
        return OK;
    }
    let Some(b) = g.buffer_mut(i) else {
        g.fail(OPERATION);
        return OK;
    };
    match (sub, bytes) {
        (false, Some(d)) => {
            b.data.clear();
            b.data.shrink_to(d.len());
            b.data.extend_from_slice(d);
            b.usage = usage;
        }
        (false, None) if v.is_null() => g.fail(VALUE),
        (false, None) => (b.data, b.usage) = (vec![0; len], usage),
        (true, Some(d)) => match b.data.get_mut(at..at + d.len()) {
            Some(o) => o.copy_from_slice(d),
            None => g.fail(VALUE),
        },
        _ => g.fail(VALUE),
    }
    OK
}
fn pointer(vm: &mut Vm, g: &mut Gl, x: &[Value], int_: bool) -> Res {
    let (i, k, ty) = (size(vm, x, 0)?, size(vm, x, 1)?, en(vm, x, 2)?);
    let j = if int_ { 3 } else { 4 };
    let norm = !int_ && arg(x, 3).truthy();
    let (st, off) = (int(vm, x, j)?, size(vm, x, j + 1)?);
    if i >= 16 || !(1..=4).contains(&k) || !(0..=255).contains(&st) {
        g.fail(VALUE);
        return OK;
    }
    if !matches!(ty, 0x1400..=0x1406 | 0x140B | 0x8368 | 0x8D9F) {
        g.fail(ENUM);
        return OK;
    }
    let b = g.array;
    if b == 0 && off != 0 {
        g.fail(OPERATION);
        return OK;
    }
    let p = &mut g.vao().p[i];
    *p = Pointer { buffer: b, size: k, ty, norm, int: int_, stride: st as usize, offset: off, ..*p };
    OK
}
fn attach(g: &mut Gl, target: u32, at: u32, a: Option<Attach>) -> Res {
    g.flush();
    let f = if target == 0x8CA8 { g.read } else { g.draw };
    let Some(f) = g.frame_mut(f) else {
        g.fail(OPERATION);
        return OK;
    };
    match at {
        0x8CE0..=0x8CE7 => f.color[at as usize - 0x8CE0] = a,
        0x8D00 => f.depth = a,
        0x8D20 => f.stencil = a,
        0x821A => (f.depth, f.stencil) = (a, a),
        _ => g.fail(ENUM),
    }
    OK
}
fn bind_frame(g: &mut Gl, t: u32, i: u32) {
    if matches!(t, 0x8D40 | 0x8CA9) {
        if g.draw != i {
            g.flush();
        }
        g.draw = i;
    }
    match t {
        0x8D40 | 0x8CA8 => g.read = i,
        0x8CA9 => {}
        _ => g.fail(ENUM),
    }
}
fn render_storage(vm: &mut Vm, g: &mut Gl, x: &[Value], k: usize) -> Res {
    let f = en(vm, x, k)?;
    let (w, h) = (size(vm, x, k + 1)?, size(vm, x, k + 2)?);
    g.flush();
    let f = if f == 0x84F9 { 0x88F0 } else { f };
    let Some(f) = format(f, 0) else {
        g.fail(ENUM);
        return OK;
    };
    if w > 8192 || h > 8192 {
        g.fail(VALUE);
        return OK;
    }
    let i = g.render;
    match g.render_mut(i) {
        Some(r) => *r = Some(Level::new(w, h, 1, f)),
        None => g.fail(OPERATION),
    }
    OK
}
fn stencil_sides(g: &mut Gl, face: u32, f: impl Fn(&mut Stencil)) -> Res {
    match face {
        0x404 => f(&mut g.s.sides[0]),
        0x405 => f(&mut g.s.sides[1]),
        0x408 => g.s.sides.iter_mut().for_each(f),
        _ => g.fail(ENUM),
    }
    OK
}
fn clear_buffer(vm: &mut Vm, g: &mut Gl, x: &[Value], b: B) -> Res {
    let (t, i) = (en(vm, x, 0)?, size(vm, x, 1)?);
    let v = words(vm, arg(x, 2), b)?;
    let at = size(vm, x, 3)?;
    let v = v.get(at..).unwrap_or(&[]);
    if v.len() < if t == 0x1800 { 4 } else { 1 } {
        g.fail(VALUE);
        return OK;
    }
    match t {
        0x1800 => {
            let c = [v[0], v[1], v[2], v[3]];
            g.clear_now(
                vec![(i, if b == B::F { Clear::Float(c.map(f32::from_bits)) } else { Clear::Bits(c) })],
                None,
                None,
            );
        }
        0x1801 => g.clear_now(vec![], Some(f32::from_bits(v[0]).clamp(0.0, 1.0)), None),
        0x1802 => g.clear_now(vec![], None, Some(v[0] as u8)),
        _ => g.fail(ENUM),
    }
    OK
}

// ---- questions ----
fn info(vm: &mut Vm, name: &str, ty: u32, count: usize) -> Value {
    let p = proto(vm, "WebGLActiveInfo");
    let o = vm.new_obj_with(Some(p), Class::Object, Internal::None);
    let s = vm.str(name);
    put(vm, o, "name", s);
    put(vm, o, "size", Value::int(count as i32));
    put(vm, o, "type", n(ty));
    Value::obj(o)
}
fn state_of(vm: &mut Vm, g: &mut Gl, k: u32) -> Res {
    let s = g.s;
    let v2 = g.v2;
    let text = |vm: &mut Vm, s: &str| Ok(vm.str(s));
    Ok(match k {
        0x1F00 => return text(vm, "Pebble"),
        0x1F01 => return text(vm, "Pebble software renderer"),
        0x9245 => return text(vm, "Pebble"),
        0x9246 => return text(vm, "Pebble software renderer"),
        0x1F02 => return text(vm, if v2 { "WebGL 2.0 (OpenGL ES 3.0)" } else { "WebGL 1.0 (OpenGL ES 2.0)" }),
        0x8B8C => return text(vm, if v2 { "WebGL GLSL ES 3.00" } else { "WebGL GLSL ES 1.0" }),
        0xB44 | 0xBE2 | 0xBD0 | 0xB90 | 0xB71 | 0xC11 | 0x8037 | 0x809E | 0x80A0 | 0x8C89 => {
            Value::bool(g.caps.get(&k) == Some(&true))
        }
        0xD33 | 0x851C | 0x84E8 => n(8192),
        0x8073 | 0x88FF => n(2048),
        0xD3A => ints(vm, &[8192, 8192]),
        0x846D => floats(vm, &[1.0, 1024.0]),
        0x846E => floats(vm, &[1.0, 16.0]),
        0x8869 | 0x8872 | 0x8B4C => n(16),
        0x8B4D => n(32),
        0x8DFB | 0x8DFD => n(1024),
        0x8DFC => n(30),
        0x8B49 | 0x8B4A => n(4096),
        0x8B4B | 0x9125 => n(120),
        0x9122 => n(124),
        0x8824 | 0x8CDF => n(8),
        0x8D57 => n(4),
        0x80E8 | 0x80E9 => n(1 << 20),
        0x8D6B => n(0xffff_fffe),
        0x84FD => Value::num(2.0),
        0x8904 => Value::int(-8),
        0x8905 => n(7),
        0x8A2B | 0x8A2D => n(16),
        0x8A2E => n(32),
        0x8A2F => n(72),
        0x8A30 => n(65536),
        0x8A31 | 0x8A33 => n(266_240),
        0x8A34 => n(256),
        0x8C80 | 0x8C8B => n(4),
        0x8C8A => n(64),
        0x9111 => n(0),
        0xD50 => n(4),
        0xD52..=0xD54 => n(8),
        0xD55 => n(if g.opts.alpha { 8 } else { 0 }),
        0xD56 => n(if g.opts.depth { 24 } else { 0 }),
        0xD57 => n(if g.opts.stencil { 8 } else { 0 }),
        0x80A8 | 0x80A9 => n(0),
        0x80AA => Value::num(1.0),
        0x80AB => Value::FALSE,
        0x86A3 => Value::obj(js::builtins::typed::new_typed(vm, js::object::Ty::U32, vec![])),
        0x8192 | 0x8B8B => n(0x1100),
        0x8894 => wrapped(g, g.array),
        0x8895 => {
            let i = g.vao().index;
            wrapped(g, i)
        }
        0x8B8D => wrapped(g, g.program),
        0x85B5 => wrapped(g, g.vao),
        0x8CA6 => wrapped(g, g.draw),
        0x8CAA => wrapped(g, g.read),
        0x8CA7 => wrapped(g, g.render),
        0x8069 => wrapped(g, g.units[g.unit][0]),
        0x8514 => wrapped(g, g.units[g.unit][1]),
        0x806A => wrapped(g, g.units[g.unit][2]),
        0x8C1D => wrapped(g, g.units[g.unit][3]),
        0x8919 => wrapped(g, g.samplers[g.unit]),
        0x8A28 => wrapped(g, g.targets.get(&0x8A11).copied().unwrap_or(0)),
        0x88ED => wrapped(g, g.targets.get(&0x88EB).copied().unwrap_or(0)),
        0x88EF => wrapped(g, g.targets.get(&0x88EC).copied().unwrap_or(0)),
        0x8C8F => wrapped(g, g.targets.get(&0x8C8E).copied().unwrap_or(0)),
        0x8F36 | 0x8F37 => wrapped(g, g.targets.get(&k).copied().unwrap_or(0)),
        0x8E25 => wrapped(g, g.targets.get(&0x8E22).copied().unwrap_or(0)),
        0x8E23 => Value::bool(g.feedback.paused),
        0x8E24 => Value::bool(g.feedback.on),
        0x84E0 => n(0x84C0 + g.unit as u32),
        0x8009 => n(s.eq[0]),
        0x883D => n(s.eq[1]),
        0x80C9 => n(s.factor[0]),
        0x80C8 => n(s.factor[1]),
        0x80CB => n(s.factor[2]),
        0x80CA => n(s.factor[3]),
        0x8005 => floats(vm, &s.constant),
        0xB21 => Value::num(s.line as f64),
        0xB45 => n(g.cull_face),
        0xB46 => n(if s.cw { 0x900 } else { 0x901 }),
        0xB70 => floats(vm, &[s.range.0, s.range.1]),
        0xB72 => Value::bool(s.depth_write),
        0xB73 => Value::num(g.clear.1 as f64),
        0xB74 => n(s.depth_func),
        0xB91 => Value::int(g.clear.2),
        0xB92 => n(s.sides[0].func),
        0xB93 => n(s.sides[0].mask),
        0xB94 => n(s.sides[0].fail),
        0xB95 => n(s.sides[0].zfail),
        0xB96 => n(s.sides[0].pass),
        0xB97 => Value::int(s.sides[0].refv),
        0xB98 => n(s.sides[0].write),
        0x8800 => n(s.sides[1].func),
        0x8801 => n(s.sides[1].fail),
        0x8802 => n(s.sides[1].zfail),
        0x8803 => n(s.sides[1].pass),
        0x8CA3 => Value::int(s.sides[1].refv),
        0x8CA4 => n(s.sides[1].mask),
        0x8CA5 => n(s.sides[1].write),
        0xBA2 => ints(vm, &s.viewport),
        0xC10 => ints(vm, &g.scissor_box),
        0xC22 => floats(vm, &g.clear.0),
        0xC23 => {
            let v = (0..4).map(|i| Value::bool(s.color_mask >> i & 1 == 1)).collect();
            Value::obj(vm.new_array(v))
        }
        0xCF5 => n(g.unpack.align as u32),
        0xD05 => n(g.pack.align as u32),
        0xCF2 => n(g.unpack.row as u32),
        0xCF3 => n(g.unpack.skip.1 as u32),
        0xCF4 => n(g.unpack.skip.0 as u32),
        0x806D => n(g.unpack.skip.2 as u32),
        0x806E => n(g.unpack.height as u32),
        0xD02 => n(g.pack.row as u32),
        0xD03 => n(g.pack.skip.1 as u32),
        0xD04 => n(g.pack.skip.0 as u32),
        0x9240 => Value::bool(g.unpack.flip),
        0x9241 => Value::bool(g.unpack.premul),
        0x9243 => n(0x9244),
        0x2A00 => Value::num(g.offset.1 as f64),
        0x8038 => Value::num(g.offset.0 as f64),
        0x8B9A => g.source(false).map_or(n(0x1401), |l| {
            n(match l.0.f.store {
                Store::F32 => 0x1406,
                Store::I32 => {
                    if l.0.f.signed {
                        0x1404
                    } else {
                        0x1405
                    }
                }
                _ => 0x1401,
            })
        }),
        0x8B9B => n(g.source(false).map_or(0x1908, |l| if l.0.f.store == Store::I32 { 0x8D99 } else { 0x1908 })),
        0xC02 => n(if g.read == 0 { g.read_buffer } else { g.frame_of(g.read).map_or(0, |f| f.read) }),
        0x8825..=0x8834 => {
            let i = k as usize - 0x8825;
            match g.frame_of(g.draw) {
                Some(f) => n(f.draw.get(i).copied().unwrap_or(0)),
                None => n(if i == 0 { g.draw_buffer } else { 0 }),
            }
        }
        _ => {
            g.fail(ENUM);
            Value::NULL
        }
    })
}
fn extension(vm: &mut Vm, g: &mut Gl, name: &str) -> Res {
    let bit = if g.v2 { 2 } else { 1 };
    let Some(e) = EXTENSIONS.iter().find(|e| e.0.eq_ignore_ascii_case(name) && e.1 & bit != 0) else { return NULL };
    if let Some(v) = g.extensions.get(e.0) {
        return Ok(*v);
    }
    let v = {
        let p = vm.new_object();
        js::builtins::tag(vm, p, e.0);
        constants(vm, p, e.2);
        let mut names: Vec<&str> = e.3.split(' ').collect();
        let end = names.pop().unwrap_or("");
        for m in names {
            let f = METHODS2.iter().find(|x| x.0 == m).unwrap();
            vm.method(p, &format!("{m}{end}"), f.1, f.2);
        }
        Value::obj(host(vm, p, T_GL, g.canvas, None, None))
    };
    g.extensions.insert(e.0, v);
    Ok(v)
}
fn program_info(vm: &mut Vm, g: &mut Gl, x: &[Value]) -> Res {
    let (i, k) = (obj(vm, g, x, 0)?, en(vm, x, 1)?);
    let Some(p) = g.prog(i) else {
        g.fail(VALUE);
        return NULL;
    };
    let l = p.linked.as_ref();
    Ok(match k {
        0x8B82 | 0x8B83 => Value::bool(l.is_some()),
        0x8B80 => Value::FALSE,
        0x8B85 => n(p.shaders.iter().filter(|s| **s != 0).count() as u32),
        0x8B86 => n(l.map_or(0, |l| l.uniforms.len()) as u32),
        0x8B89 => n(l.map_or(0, |l| l.attrs.len()) as u32),
        0x8A36 => n(l.map_or(0, |l| l.blocks.len()) as u32),
        0x8C83 => n(l.map_or(0, |l| l.feedback.len()) as u32),
        0x8C7F => n(p.captures.1.max(0x8C8C)),
        _ => {
            g.fail(ENUM);
            Value::NULL
        }
    })
}
fn location(vm: &mut Vm, g: &mut Gl, p: u32, name: &str) -> Res {
    let Some(q) = g.prog_mut(p) else { return NULL };
    let Some(l) = &q.linked else {
        g.fail(OPERATION);
        return NULL;
    };
    let mut found = None;
    for (i, u) in l.uniforms.iter().enumerate().filter(|u| u.1.block.is_none()) {
        if u.name == name {
            found = Some((i, 0));
        } else if let Some(b) = u.name.strip_suffix("[0]") {
            if let Some(r) = name.strip_prefix(b) {
                if r.is_empty() {
                    found = Some((i, 0));
                } else if let Some(k) = r.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
                    found = k.parse().ok().filter(|k| *k < u.count).map(|k: usize| (i, k));
                }
            }
        }
        if found.is_some() {
            break;
        }
    }
    let Some(f) = found else { return NULL };
    let i = q.places.iter().position(|p| *p == f).unwrap_or_else(|| {
        q.places.push(f);
        q.places.len() - 1
    });
    let pr = proto(vm, "WebGLUniformLocation");
    Ok(Value::obj(host(vm, pr, T_GLLOC, (p as u64) << 32 | i as u64, None, None)))
}
fn uniform_value(vm: &mut Vm, g: &mut Gl, x: &[Value]) -> Res {
    let p = obj(vm, g, x, 0)?;
    let h = this(vm, arg(x, 1), T_GLLOC)?.id;
    if (h >> 32) as u32 != p {
        g.fail(OPERATION);
        return NULL;
    }
    let Some((at, _, words, ty)) = g.uniform(p, h as u32 as usize) else { return NULL };
    let Some(l) = g.prog(p).and_then(|p| p.linked.as_ref()) else { return NULL };
    let v = &l.data[at..at + words];
    let one = |b: B, v: u32| match b {
        B::F => Value::num(f32::from_bits(v) as f64),
        B::I => Value::int(v as i32),
        B::U => n(v),
        B::B => Value::bool(v != 0),
    };
    Ok(match ty.base() {
        b if words == 1 => one(b, v[0]),
        B::B => {
            let v = v.iter().map(|v| one(B::B, *v)).collect();
            Value::obj(vm.new_array(v))
        }
        b => {
            let t = [js::object::Ty::F32, js::object::Ty::I32, js::object::Ty::U32][b as usize];
            let v = v.iter().flat_map(|v| v.to_le_bytes()).collect();
            Value::obj(js::builtins::typed::new_typed(vm, t, v))
        }
    })
}
fn attachment_info(vm: &mut Vm, g: &mut Gl, x: &[Value]) -> Res {
    let (t, at, k) = (en(vm, x, 0)?, en(vm, x, 1)?, en(vm, x, 2)?);
    let f = if t == 0x8CA8 { g.read } else { g.draw };
    let (a, l) = match g.frame_of(f) {
        Some(f) => {
            let a = match at {
                0x8CE0..=0x8CE7 => f.color[at as usize - 0x8CE0],
                0x8D20 => f.stencil,
                _ => f.depth,
            };
            (a, a.as_ref().and_then(|a| g.level_of(a)).map(|l| l.f))
        }
        None => (None, Some(g.color.f)),
    };
    let bit = |i: u32| n(l.filter(|l| l.mask >> i & 1 == 1 && l.store != Store::Depth).map_or(0, |_| 8));
    Ok(match k {
        0x8CD0 => n(match (f, a) {
            (0, _) => 0x8218,
            (_, None) => 0,
            (_, Some(a)) => {
                if a.texture {
                    0x1702
                } else {
                    0x8D41
                }
            }
        }),
        0x8CD1 => a.map_or(Value::NULL, |a| wrapped(g, a.id)),
        0x8CD2 => n(a.map_or(0, |a| a.level as u32)),
        0x8CD3 => {
            let cube = a.is_some_and(|a| g.texture(a.id).is_some_and(|t| t.dim == Some(Dim::Cube)));
            n(if cube { 0x8515 + a.unwrap().layer as u32 } else { 0 })
        }
        0x8CD4 => n(a.map_or(0, |a| a.layer as u32)),
        0x8210 => n(if l.is_some_and(|l| l.srgb) { 0x8C40 } else { 0x2601 }),
        0x8211 => n(match l.map(|l| (l.store, l.signed)) {
            Some((Store::F32, _)) => 0x1406,
            Some((Store::I32, s)) => {
                if s {
                    0x1404
                } else {
                    0x1405
                }
            }
            _ => 0x8C17,
        }),
        0x8212..=0x8215 => bit(k - 0x8212),
        0x8216 => n(l.filter(|l| l.store == Store::Depth).map_or(0, |_| 24)),
        0x8217 => n(l.filter(|l| l.stencil).map_or(0, |_| 8)),
        _ => {
            g.fail(ENUM);
            Value::NULL
        }
    })
}
fn unpack(vm: &mut Vm, g: &mut Gl, x: &[Value]) -> Res {
    let (k, b) = (en(vm, x, 0)?, arg(x, 1).truthy());
    let v = if arg(x, 1).is_nullish() { 0 } else { size(vm, x, 1)? };
    match k {
        0x9240 => g.unpack.flip = b,
        0x9241 => g.unpack.premul = b,
        0xCF5 | 0xD05 if !matches!(v, 1 | 2 | 4 | 8) => g.fail(VALUE),
        0xCF5 => g.unpack.align = v,
        0xD05 => g.pack.align = v,
        0xCF2 => g.unpack.row = v,
        0xCF3 => g.unpack.skip.1 = v,
        0xCF4 => g.unpack.skip.0 = v,
        0x806D => g.unpack.skip.2 = v,
        0x806E => g.unpack.height = v,
        0xD02 => g.pack.row = v,
        0xD03 => g.pack.skip.1 = v,
        0xD04 => g.pack.skip.0 = v,
        0x9243 => {}
        _ => g.fail(ENUM),
    }
    OK
}
fn real(vm: &mut Vm, x: &[Value], i: usize) -> Res<f32> {
    farg(vm, x, i)
}

static METHODS: Api = api! {
    "getContextAttributes" 0 |vm, g, _x| {
        let o = vm.new_object();
        let p = g.opts;
        for (k, v) in [("alpha", p.alpha), ("depth", p.depth), ("stencil", p.stencil), ("antialias", false), ("premultipliedAlpha", p.premultiplied), ("preserveDrawingBuffer", p.preserve), ("failIfMajorPerformanceCaveat", false), ("desynchronized", false)] {
            put(vm, o, k, Value::bool(v));
        }
        let s = vm.str("default");
        put(vm, o, "powerPreference", s);
        Ok(Value::obj(o))
    };
    "isContextLost" 0 |_vm, g, _x| Ok(Value::bool(g.lost));
    "getSupportedExtensions" 0 |vm, g, _x| {
        let bit = if g.v2 { 2 } else { 1 };
        let v = EXTENSIONS.iter().filter(|e| e.1 & bit != 0).map(|e| vm.str(e.0)).collect();
        Ok(Value::obj(vm.new_array(v)))
    };
    "getError" 0 |_vm, g, _x| Ok(n(std::mem::take(&mut g.error)));
    "getParameter" 1 |vm, g, x| { let k = en(vm, x, 0)?; state_of(vm, g, k) };
    "activeTexture" 1 |vm, g, x| {
        let u = en(vm, x, 0)?.wrapping_sub(0x84C0) as usize;
        if u < UNITS { g.unit = u } else { g.fail(ENUM) }
        OK
    };
    "attachShader" 2 |vm, g, x| {
        let (p, s) = (obj(vm, g, x, 0)?, obj(vm, g, x, 1)?);
        let Some(k) = g.shader(s).map(|s| !s.vertex as usize) else { g.fail(VALUE); return OK };
        match g.prog_mut(p) {
            Some(p) if p.shaders[k] == 0 => p.shaders[k] = s,
            _ => g.fail(OPERATION),
        }
        OK
    };
    "detachShader" 2 |vm, g, x| {
        let (p, s) = (obj(vm, g, x, 0)?, obj(vm, g, x, 1)?);
        if let Some(p) = g.prog_mut(p) {
            p.shaders.iter_mut().filter(|q| **q == s).for_each(|q| *q = 0);
        }
        OK
    };
    "bindAttribLocation" 3 |vm, g, x| {
        let (p, i, s) = (obj(vm, g, x, 0)?, size(vm, x, 1)?, sarg(vm, x, 2)?);
        if i >= 16 { g.fail(VALUE); return OK }
        if let Some(p) = g.prog_mut(p) { p.bound.insert(s, i); }
        OK
    };
    "bindBuffer" 2 |vm, g, x| { let (t, i) = (en(vm, x, 0)?, obj(vm, g, x, 1)?); bind_buffer(g, t, i); OK };
    "bindFramebuffer" 2 |vm, g, x| { let (t, i) = (en(vm, x, 0)?, obj(vm, g, x, 1)?); bind_frame(g, t, i); OK };
    "bindRenderbuffer" 2 |vm, g, x| { g.render = obj(vm, g, x, 1)?; OK };
    "bindTexture" 2 |vm, g, x| {
        let (t, i) = (en(vm, x, 0)?, obj(vm, g, x, 1)?);
        let Some(d) = dim_of(t).filter(|_| t < 0x8515 || t == 0x8C1A) else { g.fail(ENUM); return OK };
        if i != 0 {
            let Some(t) = g.texture_mut(i) else { g.fail(OPERATION); return OK };
            if *t.dim.get_or_insert(d) != d { g.fail(OPERATION); return OK }
        }
        g.units[g.unit][d as usize] = i;
        OK
    };
    "blendColor" 4 |vm, g, x| { for i in 0..4 { g.s.constant[i] = real(vm, x, i)?; } OK };
    "blendEquation" 1 |vm, g, x| { g.s.eq = [en(vm, x, 0)?; 2]; OK };
    "blendEquationSeparate" 2 |vm, g, x| { g.s.eq = [en(vm, x, 0)?, en(vm, x, 1)?]; OK };
    "blendFunc" 2 |vm, g, x| { let (a, b) = (en(vm, x, 0)?, en(vm, x, 1)?); g.s.factor = [a, b, a, b]; OK };
    "blendFuncSeparate" 4 |vm, g, x| { for i in 0..4 { g.s.factor[i] = en(vm, x, i)?; } OK };
    "bufferData" 3 |vm, g, x| buffer_data(vm, g, x, false);
    "bufferSubData" 3 |vm, g, x| buffer_data(vm, g, x, true);
    "checkFramebufferStatus" 1 |vm, g, x| { let t = en(vm, x, 0)?; Ok(n(g.status(if t == 0x8CA8 { g.read } else { g.draw }))) };
    "clear" 1 |vm, g, x| {
        let m = en(vm, x, 0)?;
        let c = g.clear;
        let k = g.frame_of(g.draw).map_or(1, |f| f.draw.len());
        let colors = if m & 0x4000 != 0 { (0..k).map(|i| (i, Clear::Float(c.0))).collect() } else { vec![] };
        g.clear_now(colors, (m & 0x100 != 0).then_some(c.1), (m & 0x400 != 0).then_some(c.2 as u8));
        OK
    };
    "clearColor" 4 |vm, g, x| { for i in 0..4 { g.clear.0[i] = real(vm, x, i)?; } OK };
    "clearDepth" 1 |vm, g, x| { g.clear.1 = real(vm, x, 0)?.clamp(0.0, 1.0); OK };
    "clearStencil" 1 |vm, g, x| { g.clear.2 = int(vm, x, 0)?; OK };
    "colorMask" 4 |_vm, g, x| { g.s.color_mask = (0..4).map(|i| (arg(x, i).truthy() as u8) << i).sum(); OK };
    "compileShader" 1 |vm, g, x| { let i = obj(vm, g, x, 0)?; g.compile(i); OK };
    "compressedTexImage2D" 7 |_vm, g, _x| { g.fail(ENUM); OK };
    "compressedTexSubImage2D" 8 |_vm, g, _x| { g.fail(ENUM); OK };
    "copyTexImage2D" 8 |vm, g, x| copy(vm, g, x, false, false);
    "copyTexSubImage2D" 8 |vm, g, x| copy(vm, g, x, true, false);
    "createBuffer" 0 |vm, g, _x| create!(vm, g, "WebGLBuffer", Thing::Buffer(Buffer::default()));
    "createFramebuffer" 0 |vm, g, _x| create!(vm, g, "WebGLFramebuffer", Thing::Frame(Box::new(Frame { color: [None; 8], depth: None, stencil: None, draw: vec![0x8CE0], read: 0x8CE0 })));
    "createProgram" 0 |vm, g, _x| create!(vm, g, "WebGLProgram", Thing::Program(Box::default()));
    "createRenderbuffer" 0 |vm, g, _x| create!(vm, g, "WebGLRenderbuffer", Thing::Render(None));
    "createShader" 1 |vm, g, x| {
        let t = en(vm, x, 0)?;
        if !matches!(t, 0x8B30 | 0x8B31) { g.fail(ENUM); return NULL }
        create!(vm, g, "WebGLShader", Thing::Shader(Source { vertex: t == 0x8B31, text: String::new(), done: None }))
    };
    "createTexture" 0 |vm, g, _x| create!(vm, g, "WebGLTexture", Thing::Texture(Texture { max: 1000, ..Default::default() }));
    "cullFace" 1 |vm, g, x| { g.cull_face = en(vm, x, 0)?; OK };
    "deleteBuffer" 1 |vm, g, x| delete(vm, g, x);
    "deleteFramebuffer" 1 |vm, g, x| delete(vm, g, x);
    "deleteProgram" 1 |vm, g, x| delete(vm, g, x);
    "deleteRenderbuffer" 1 |vm, g, x| delete(vm, g, x);
    // Programs keep what they were linked from.
    "deleteShader" 1 |_vm, _g, _x| OK;
    "deleteTexture" 1 |vm, g, x| delete(vm, g, x);
    "depthFunc" 1 |vm, g, x| { g.s.depth_func = en(vm, x, 0)?; OK };
    "depthMask" 1 |_vm, g, x| { g.s.depth_write = arg(x, 0).truthy(); OK };
    "depthRange" 2 |vm, g, x| { g.s.range = (real(vm, x, 0)?.clamp(0.0, 1.0), real(vm, x, 1)?.clamp(0.0, 1.0)); OK };
    "disable" 1 |vm, g, x| { let c = en(vm, x, 0)?; enable(g, c, false) };
    "disableVertexAttribArray" 1 |vm, g, x| { let i = size(vm, x, 0)?; if i < 16 { g.vao().p[i].on = false } else { g.fail(VALUE) } OK };
    "drawArrays" 3 |vm, g, x| draw(vm, g, x, false, 1);
    "drawElements" 4 |vm, g, x| draw(vm, g, x, true, 1);
    "enable" 1 |vm, g, x| { let c = en(vm, x, 0)?; enable(g, c, true) };
    "enableVertexAttribArray" 1 |vm, g, x| { let i = size(vm, x, 0)?; if i < 16 { g.vao().p[i].on = true } else { g.fail(VALUE) } OK };
    "finish" 0 |_vm, g, _x| { g.flush(); OK };
    "flush" 0 |_vm, _g, _x| OK;
    "framebufferRenderbuffer" 4 |vm, g, x| {
        let (t, a, i) = (en(vm, x, 0)?, en(vm, x, 1)?, obj(vm, g, x, 3)?);
        attach(g, t, a, (i != 0).then_some(Attach { id: i, texture: false, level: 0, layer: 0 }))
    };
    "framebufferTexture2D" 5 |vm, g, x| {
        let (t, a, k, i, l) = (en(vm, x, 0)?, en(vm, x, 1)?, en(vm, x, 2)?, obj(vm, g, x, 3)?, size(vm, x, 4)?);
        let layer = if (0x8515..=0x851A).contains(&k) { k as usize - 0x8515 } else { 0 };
        attach(g, t, a, (i != 0).then_some(Attach { id: i, texture: true, level: l, layer }))
    };
    "frontFace" 1 |vm, g, x| { g.s.cw = en(vm, x, 0)? == 0x900; OK };
    "generateMipmap" 1 |vm, g, x| {
        let t = en(vm, x, 0)?;
        g.flush();
        let v2 = g.v2;
        let dim = dim_of(t);
        let Some(x) = g.bound_texture(t) else { g.fail(OPERATION); return OK };
        let mut b = x.base;
        let Some(Some(l)) = x.levels.get(b) else { g.fail(OPERATION); return OK };
        if !v2 && !(l.w.is_power_of_two() && l.h.is_power_of_two()) || matches!(l.f.store, Store::I32 | Store::Depth) { g.fail(OPERATION); return OK }
        let end = x.fixed.unwrap_or(99).min(x.max.saturating_add(1));
        while b + 1 < end {
            let l = x.levels[b].as_ref().unwrap();
            if l.w == 1 && l.h == 1 && (dim != Some(Dim::D3) || l.d == 1) { break }
            let s = shrink(l, dim != Some(Dim::D3));
            let f = x.faces[b];
            b += 1;
            *x.level(b) = Some(s);
            x.faces[b] = f;
        }
        OK
    };
    "getActiveAttrib" 2 |vm, g, x| {
        let (p, i) = (obj(vm, g, x, 0)?, size(vm, x, 1)?);
        match g.prog(p).and_then(|p| p.linked.as_ref()?.attrs.get(i)) {
            Some((n, t, _)) => Ok(info(vm, n, type_enum(t), 1)),
            None => { g.fail(VALUE); NULL }
        }
    };
    "getActiveUniform" 2 |vm, g, x| {
        let (p, i) = (obj(vm, g, x, 0)?, size(vm, x, 1)?);
        match g.prog(p).and_then(|p| p.linked.as_ref()?.uniforms.get(i)) {
            Some(u) => Ok(info(vm, &u.name, type_enum(&u.ty), u.count)),
            None => { g.fail(VALUE); NULL }
        }
    };
    "getAttachedShaders" 1 |vm, g, x| {
        let p = obj(vm, g, x, 0)?;
        let v = g.prog(p).map_or(vec![], |p| p.shaders.iter().filter(|s| **s != 0).map(|s| wrapped(g, *s)).collect());
        Ok(Value::obj(vm.new_array(v)))
    };
    "getAttribLocation" 2 |vm, g, x| {
        let (p, s) = (obj(vm, g, x, 0)?, sarg(vm, x, 1)?);
        let l = g.prog(p).and_then(|p| p.linked.as_ref()?.attrs.iter().find(|a| a.0 == s));
        Ok(Value::int(l.map_or(-1, |a| a.2 as i32)))
    };
    "getBufferParameter" 2 |vm, g, x| {
        let (t, k) = (en(vm, x, 0)?, en(vm, x, 1)?);
        let b = g.bound(t);
        Ok(g.buffer(b).map_or(Value::NULL, |b| n(if k == 0x8764 { b.data.len() as u32 } else { b.usage })))
    };
    "getExtension" 1 |vm, g, x| {
        let s = sarg(vm, x, 0)?;
        extension(vm, g, &s)
    };
    "getFramebufferAttachmentParameter" 3 |vm, g, x| attachment_info(vm, g, x);
    "getProgramInfoLog" 1 |vm, g, x| { let p = obj(vm, g, x, 0)?; Ok(g.prog(p).map_or(Value::NULL, |p| vm.str(&p.log))) };
    "getProgramParameter" 2 |vm, g, x| program_info(vm, g, x);
    "getRenderbufferParameter" 2 |vm, g, x| {
        let k = en(vm, x, 1)?;
        let Some(Some(l)) = g.render_of(g.render) else { return NULL };
        let bit = |i: u32| if l.f.store != Store::Depth && l.f.mask >> i & 1 == 1 { 8 } else { 0 };
        Ok(n(match k {
            0x8D42 => l.w as u32,
            0x8D43 => l.h as u32,
            0x8D44 => l.f.id,
            0x8D50..=0x8D53 => bit(k - 0x8D50),
            0x8D54 if l.f.store == Store::Depth => 24,
            0x8D55 if l.f.stencil => 8,
            _ => 0,
        }))
    };
    "getShaderInfoLog" 1 |vm, g, x| {
        let i = obj(vm, g, x, 0)?;
        Ok(match g.shader(i) { Some(Source { done: Some(Err(e)), .. }) => vm.str(e), Some(_) => vm.str(""), None => Value::NULL })
    };
    "getShaderParameter" 2 |vm, g, x| {
        let (i, k) = (obj(vm, g, x, 0)?, en(vm, x, 1)?);
        let Some(s) = g.shader(i) else { g.fail(VALUE); return NULL };
        Ok(match k {
            0x8B4F => n(if s.vertex { 0x8B31 } else { 0x8B30 }),
            0x8B81 => Value::bool(matches!(s.done, Some(Ok(_)))),
            _ => Value::FALSE,
        })
    };
    "getShaderPrecisionFormat" 2 |vm, _g, x| {
        let k = en(vm, x, 1)?;
        let p = proto(vm, "WebGLShaderPrecisionFormat");
        let o = vm.new_obj_with(Some(p), Class::Object, Internal::None);
        let (a, b, c) = if k < 0x8DF3 { (127, 127, 23) } else { (31, 30, 0) };
        put(vm, o, "rangeMin", Value::int(a));
        put(vm, o, "rangeMax", Value::int(b));
        put(vm, o, "precision", Value::int(c));
        Ok(Value::obj(o))
    };
    "getShaderSource" 1 |vm, g, x| { let i = obj(vm, g, x, 0)?; Ok(g.shader(i).map_or(Value::NULL, |s| vm.str(&s.text))) };
    "getTexParameter" 2 |vm, g, x| get_parameter(vm, g, x, false);
    "getUniform" 2 |vm, g, x| uniform_value(vm, g, x);
    "getUniformLocation" 2 |vm, g, x| { let (p, s) = (obj(vm, g, x, 0)?, sarg(vm, x, 1)?); location(vm, g, p, &s) };
    "getVertexAttrib" 2 |vm, g, x| {
        let (i, k) = (size(vm, x, 0)?, en(vm, x, 1)?);
        if i >= 16 { g.fail(VALUE); return NULL }
        let p = g.vao().p[i];
        Ok(match k {
            0x8622 => Value::bool(p.on),
            0x8623 => n(p.size as u32),
            0x8624 => n(p.stride as u32),
            0x8625 => n(p.ty),
            0x886A => Value::bool(p.norm),
            0x889F => wrapped(g, p.buffer),
            0x88FE => n(p.divisor),
            0x88FD => Value::bool(p.int),
            0x8626 => floats(vm, &g.values[i].map(f32::from_bits)),
            _ => { g.fail(ENUM); Value::NULL }
        })
    };
    "getVertexAttribOffset" 2 |vm, g, x| { let i = size(vm, x, 0)?.min(15); Ok(n(g.vao().p[i].offset as u32)) };
    "hint" 2 |_vm, _g, _x| OK;
    "isBuffer" 1 |vm, g, x| { let i = obj(vm, g, x, 0)?; Ok(Value::bool(g.buffer(i).is_some_and(|b| b.index.is_some()))) };
    "isEnabled" 1 |vm, g, x| { let c = en(vm, x, 0)?; Ok(Value::bool(g.caps.get(&c) == Some(&true))) };
    "isFramebuffer" 1 |vm, g, x| is_kind!(vm, g, x, Frame);
    "isProgram" 1 |vm, g, x| is_kind!(vm, g, x, Program);
    "isRenderbuffer" 1 |vm, g, x| is_kind!(vm, g, x, Render);
    "isShader" 1 |vm, g, x| is_kind!(vm, g, x, Shader);
    // Names become objects when they are bound.
    "isTexture" 1 |vm, g, x| { let i = obj(vm, g, x, 0)?; Ok(Value::bool(g.texture(i).is_some_and(|t| t.dim.is_some()))) };
    "lineWidth" 1 |vm, g, x| { let w = real(vm, x, 0)?; if w > 0.0 { g.s.line = w.min(16.0) } else { g.fail(VALUE) } OK };
    "linkProgram" 1 |vm, g, x| { let i = obj(vm, g, x, 0)?; g.link(i); OK };
    "pixelStorei" 2 |vm, g, x| unpack(vm, g, x);
    "polygonOffset" 2 |vm, g, x| { g.offset = (real(vm, x, 0)?, real(vm, x, 1)?); OK };
    "readPixels" 7 |vm, g, x| read_pixels(vm, g, x);
    "renderbufferStorage" 4 |vm, g, x| render_storage(vm, g, x, 1);
    "sampleCoverage" 2 |_vm, _g, _x| OK;
    "scissor" 4 |vm, g, x| {
        for i in 0..4 { g.scissor_box[i] = int(vm, x, i)?; }
        if g.scissor.is_some() { g.scissor = Some(g.scissor_box); }
        OK
    };
    "shaderSource" 2 |vm, g, x| { let (i, s) = (obj(vm, g, x, 0)?, sarg(vm, x, 1)?); if let Some(h) = g.shader_mut(i) { h.text = s; } OK };
    "stencilFunc" 3 |vm, g, x| { let (f, r, m) = (en(vm, x, 0)?, int(vm, x, 1)?, en(vm, x, 2)?); stencil_sides(g, 0x408, |s| (s.func, s.refv, s.mask) = (f, r, m)) };
    "stencilFuncSeparate" 4 |vm, g, x| { let (k, f, r, m) = (en(vm, x, 0)?, en(vm, x, 1)?, int(vm, x, 2)?, en(vm, x, 3)?); stencil_sides(g, k, |s| (s.func, s.refv, s.mask) = (f, r, m)) };
    "stencilMask" 1 |vm, g, x| { let m = en(vm, x, 0)?; stencil_sides(g, 0x408, |s| s.write = m) };
    "stencilMaskSeparate" 2 |vm, g, x| { let (k, m) = (en(vm, x, 0)?, en(vm, x, 1)?); stencil_sides(g, k, |s| s.write = m) };
    "stencilOp" 3 |vm, g, x| { let (a, b, c) = (en(vm, x, 0)?, en(vm, x, 1)?, en(vm, x, 2)?); stencil_sides(g, 0x408, |s| (s.fail, s.zfail, s.pass) = (a, b, c)) };
    "stencilOpSeparate" 4 |vm, g, x| { let (k, a, b, c) = (en(vm, x, 0)?, en(vm, x, 1)?, en(vm, x, 2)?, en(vm, x, 3)?); stencil_sides(g, k, |s| (s.fail, s.zfail, s.pass) = (a, b, c)) };
    "texImage2D" 9 |vm, g, x| image(vm, g, x, false, false);
    "texSubImage2D" 9 |vm, g, x| image(vm, g, x, true, false);
    "texParameterf" 3 |vm, g, x| parameter(vm, g, x, false);
    "texParameteri" 3 |vm, g, x| parameter(vm, g, x, false);
    "uniform1f" 2 |vm, g, x| scalars(vm, g, x, B::F, 1);
    "uniform2f" 3 |vm, g, x| scalars(vm, g, x, B::F, 2);
    "uniform3f" 4 |vm, g, x| scalars(vm, g, x, B::F, 3);
    "uniform4f" 5 |vm, g, x| scalars(vm, g, x, B::F, 4);
    "uniform1i" 2 |vm, g, x| scalars(vm, g, x, B::I, 1);
    "uniform2i" 3 |vm, g, x| scalars(vm, g, x, B::I, 2);
    "uniform3i" 4 |vm, g, x| scalars(vm, g, x, B::I, 3);
    "uniform4i" 5 |vm, g, x| scalars(vm, g, x, B::I, 4);
    "uniform1fv" 2 |vm, g, x| vector(vm, g, x, B::F, 1);
    "uniform2fv" 2 |vm, g, x| vector(vm, g, x, B::F, 2);
    "uniform3fv" 2 |vm, g, x| vector(vm, g, x, B::F, 3);
    "uniform4fv" 2 |vm, g, x| vector(vm, g, x, B::F, 4);
    "uniform1iv" 2 |vm, g, x| vector(vm, g, x, B::I, 1);
    "uniform2iv" 2 |vm, g, x| vector(vm, g, x, B::I, 2);
    "uniform3iv" 2 |vm, g, x| vector(vm, g, x, B::I, 3);
    "uniform4iv" 2 |vm, g, x| vector(vm, g, x, B::I, 4);
    "uniformMatrix2fv" 3 |vm, g, x| matrix(vm, g, x, 2, 2);
    "uniformMatrix3fv" 3 |vm, g, x| matrix(vm, g, x, 3, 3);
    "uniformMatrix4fv" 3 |vm, g, x| matrix(vm, g, x, 4, 4);
    "useProgram" 1 |vm, g, x| {
        let i = obj(vm, g, x, 0)?;
        if i != 0 && g.prog(i).is_none_or(|p| p.linked.is_none()) { g.fail(OPERATION) } else { g.program = i }
        OK
    };
    "validateProgram" 1 |_vm, _g, _x| OK;
    "vertexAttrib1f" 2 |vm, g, x| attribute(vm, g, x, B::F, 1, false);
    "vertexAttrib2f" 3 |vm, g, x| attribute(vm, g, x, B::F, 2, false);
    "vertexAttrib3f" 4 |vm, g, x| attribute(vm, g, x, B::F, 3, false);
    "vertexAttrib4f" 5 |vm, g, x| attribute(vm, g, x, B::F, 4, false);
    "vertexAttrib1fv" 2 |vm, g, x| attribute(vm, g, x, B::F, 1, true);
    "vertexAttrib2fv" 2 |vm, g, x| attribute(vm, g, x, B::F, 2, true);
    "vertexAttrib3fv" 2 |vm, g, x| attribute(vm, g, x, B::F, 3, true);
    "vertexAttrib4fv" 2 |vm, g, x| attribute(vm, g, x, B::F, 4, true);
    "vertexAttribPointer" 6 |vm, g, x| pointer(vm, g, x, false);
    "viewport" 4 |vm, g, x| {
        let v = [int(vm, x, 0)?, int(vm, x, 1)?, int(vm, x, 2)?, int(vm, x, 3)?];
        if v[2] < 0 || v[3] < 0 { g.fail(VALUE) } else { g.s.viewport = [v[0].clamp(-8192, 8192), v[1].clamp(-8192, 8192), v[2].min(8192), v[3].min(8192)] }
        OK
    };
    "makeXRCompatible" 0 |vm, _g, _x| vm.type_err("WebXR is not supported.");
};
static METHODS2: Api = api! {
    "createVertexArray" 0 |vm, g, _x| create!(vm, g, "WebGLVertexArrayObject", Thing::Vao(Box::default()));
    "deleteVertexArray" 1 |vm, g, x| delete(vm, g, x);
    "isVertexArray" 1 |vm, g, x| is_kind!(vm, g, x, Vao);
    "bindVertexArray" 1 |vm, g, x| { g.vao = obj(vm, g, x, 0)?; OK };
    "drawArraysInstanced" 4 |vm, g, x| { let k = size(vm, x, 3)?; draw(vm, g, x, false, k) };
    "drawElementsInstanced" 5 |vm, g, x| { let k = size(vm, x, 4)?; draw(vm, g, x, true, k) };
    "drawRangeElements" 6 |vm, g, x| { let y = [arg(x, 0), arg(x, 3), arg(x, 4), arg(x, 5)]; draw(vm, g, &y, true, 1) };
    "vertexAttribDivisor" 2 |vm, g, x| { let (i, d) = (size(vm, x, 0)?, en(vm, x, 1)?); if i < 16 { g.vao().p[i].divisor = d } else { g.fail(VALUE) } OK };
    "vertexAttribIPointer" 5 |vm, g, x| pointer(vm, g, x, true);
    "vertexAttribI4i" 5 |vm, g, x| attribute(vm, g, x, B::I, 4, false);
    "vertexAttribI4ui" 5 |vm, g, x| attribute(vm, g, x, B::U, 4, false);
    "vertexAttribI4iv" 2 |vm, g, x| attribute(vm, g, x, B::I, 4, true);
    "vertexAttribI4uiv" 2 |vm, g, x| attribute(vm, g, x, B::U, 4, true);
    "drawBuffers" 1 |vm, g, x| {
        let v = words(vm, arg(x, 0), B::U)?;
        g.flush();
        let d = g.draw;
        match g.frame_mut(d) {
            Some(f) if v.len() <= 8 && v.iter().enumerate().all(|(i, v)| *v == 0 || *v == 0x8CE0 + i as u32) => f.draw = v,
            None if v.len() == 1 => g.draw_buffer = v[0],
            _ => g.fail(OPERATION),
        }
        OK
    };
    "readBuffer" 1 |vm, g, x| {
        let v = en(vm, x, 0)?;
        let r = g.read;
        match g.frame_mut(r) { Some(f) => f.read = v, None => g.read_buffer = v }
        OK
    };
    "loseContext" 0 |_vm, g, _x| { g.lost = true; OK };
    "restoreContext" 0 |_vm, g, _x| { g.lost = false; OK };
    "copyBufferSubData" 5 |vm, g, x| {
        let (a, b) = (en(vm, x, 0)?, en(vm, x, 1)?);
        let (s, d, k) = (size(vm, x, 2)?, size(vm, x, 3)?, size(vm, x, 4)?);
        let (a, b) = (g.bound(a), g.bound(b));
        let v = g.buffer(a).and_then(|b| b.data.get(s..s + k)).map(|v| v.to_vec());
        match (v, g.buffer_mut(b).and_then(|b| b.data.get_mut(d..d + k))) {
            (Some(v), Some(o)) => o.copy_from_slice(&v),
            _ => g.fail(VALUE),
        }
        OK
    };
    "getBufferSubData" 3 |vm, g, x| {
        let (t, s) = (en(vm, x, 0)?, size(vm, x, 1)?);
        let i = g.bound(t);
        let Some((d, ty)) = raw(arg(x, 2)) else { return OK };
        let z = ty.map_or(1, |t| t.size());
        let (a, k) = (size(vm, x, 3)? * z, size(vm, x, 4)? * z);
        let e = if k == 0 { d.len() } else { a + k };
        let Some(d) = d.get_mut(a..e) else { g.fail(VALUE); return OK };
        match g.buffer(i).and_then(|b| b.data.get(s..s + d.len())) { Some(v) => d.copy_from_slice(v), None => g.fail(VALUE) }
        OK
    };
    "blitFramebuffer" 10 |vm, g, x| blit(vm, g, x);
    "framebufferTextureLayer" 5 |vm, g, x| {
        let (t, a, i, l, z) = (en(vm, x, 0)?, en(vm, x, 1)?, obj(vm, g, x, 2)?, size(vm, x, 3)?, size(vm, x, 4)?);
        attach(g, t, a, (i != 0).then_some(Attach { id: i, texture: true, level: l, layer: z }))
    };
    "invalidateFramebuffer" 2 |_vm, _g, _x| OK;
    "invalidateSubFramebuffer" 6 |_vm, _g, _x| OK;
    "getInternalformatParameter" 3 |vm, _g, _x| Ok(ints(vm, &[]));
    "renderbufferStorageMultisample" 5 |vm, g, x| render_storage(vm, g, x, 2);
    "texStorage2D" 5 |vm, g, x| storage(vm, g, x, false);
    "texStorage3D" 6 |vm, g, x| storage(vm, g, x, true);
    "texImage3D" 10 |vm, g, x| image(vm, g, x, false, true);
    "texSubImage3D" 11 |vm, g, x| image(vm, g, x, true, true);
    "copyTexSubImage3D" 9 |vm, g, x| copy(vm, g, x, true, true);
    "compressedTexImage3D" 8 |_vm, g, _x| { g.fail(ENUM); OK };
    "compressedTexSubImage3D" 9 |_vm, g, _x| { g.fail(ENUM); OK };
    "getFragDataLocation" 2 |vm, g, x| {
        let (p, s) = (obj(vm, g, x, 0)?, sarg(vm, x, 1)?);
        let l = g.prog(p).and_then(|p| p.linked.as_ref()?.outs.iter().find(|a| a.0 == s));
        Ok(Value::int(l.map_or(-1, |a| a.1 as i32)))
    };
    "uniform1ui" 2 |vm, g, x| scalars(vm, g, x, B::U, 1);
    "uniform2ui" 3 |vm, g, x| scalars(vm, g, x, B::U, 2);
    "uniform3ui" 4 |vm, g, x| scalars(vm, g, x, B::U, 3);
    "uniform4ui" 5 |vm, g, x| scalars(vm, g, x, B::U, 4);
    "uniform1uiv" 2 |vm, g, x| vector(vm, g, x, B::U, 1);
    "uniform2uiv" 2 |vm, g, x| vector(vm, g, x, B::U, 2);
    "uniform3uiv" 2 |vm, g, x| vector(vm, g, x, B::U, 3);
    "uniform4uiv" 2 |vm, g, x| vector(vm, g, x, B::U, 4);
    "uniformMatrix2x3fv" 3 |vm, g, x| matrix(vm, g, x, 2, 3);
    "uniformMatrix2x4fv" 3 |vm, g, x| matrix(vm, g, x, 2, 4);
    "uniformMatrix3x2fv" 3 |vm, g, x| matrix(vm, g, x, 3, 2);
    "uniformMatrix3x4fv" 3 |vm, g, x| matrix(vm, g, x, 3, 4);
    "uniformMatrix4x2fv" 3 |vm, g, x| matrix(vm, g, x, 4, 2);
    "uniformMatrix4x3fv" 3 |vm, g, x| matrix(vm, g, x, 4, 3);
    "clearBufferfv" 3 |vm, g, x| clear_buffer(vm, g, x, B::F);
    "clearBufferiv" 3 |vm, g, x| clear_buffer(vm, g, x, B::I);
    "clearBufferuiv" 3 |vm, g, x| clear_buffer(vm, g, x, B::U);
    "clearBufferfi" 4 |vm, g, x| { let (d, s) = (real(vm, x, 2)?, int(vm, x, 3)?); g.clear_now(vec![], Some(d.clamp(0.0, 1.0)), Some(s as u8)); OK };
    "createQuery" 0 |vm, g, _x| create!(vm, g, "WebGLQuery", Thing::Query(0));
    "deleteQuery" 1 |vm, g, x| delete(vm, g, x);
    "isQuery" 1 |vm, g, x| is_kind!(vm, g, x, Query);
    "beginQuery" 2 |vm, g, x| { let (t, i) = (en(vm, x, 0)?, obj(vm, g, x, 1)?); g.things.insert(i, Thing::Query(0)); g.query.insert(t, i); OK };
    "endQuery" 1 |vm, g, x| { let t = en(vm, x, 0)?; g.query.remove(&t); OK };
    "getQuery" 2 |vm, g, x| { let t = en(vm, x, 0)?; Ok(wrapped(g, g.query.get(&t).copied().unwrap_or(0))) };
    "getQueryParameter" 2 |vm, g, x| {
        let (i, k) = (obj(vm, g, x, 0)?, en(vm, x, 1)?);
        let v = if let Some(Thing::Query(v)) = g.things.get(&i) { *v } else { 0 };
        Ok(if k == 0x8867 { Value::TRUE } else { n(v) })
    };
    "createSampler" 0 |vm, g, _x| create!(vm, g, "WebGLSampler", Thing::Sampler(Sampling::default()));
    "deleteSampler" 1 |vm, g, x| delete(vm, g, x);
    "isSampler" 1 |vm, g, x| is_kind!(vm, g, x, Sampler);
    "bindSampler" 2 |vm, g, x| { let (u, i) = (size(vm, x, 0)?, obj(vm, g, x, 1)?); if u < UNITS { g.samplers[u] = i } else { g.fail(VALUE) } OK };
    "samplerParameteri" 3 |vm, g, x| parameter(vm, g, x, true);
    "samplerParameterf" 3 |vm, g, x| parameter(vm, g, x, true);
    "getSamplerParameter" 2 |vm, g, x| get_parameter(vm, g, x, true);
    "fenceSync" 2 |vm, g, _x| create!(vm, g, "WebGLSync", Thing::Sync);
    "isSync" 1 |vm, g, x| { let i = obj(vm, g, x, 0)?; Ok(Value::bool(matches!(g.things.get(&i), Some(Thing::Sync)))) };
    "deleteSync" 1 |vm, g, x| delete(vm, g, x);
    "clientWaitSync" 3 |_vm, g, _x| { g.flush(); Ok(n(0x911A)) };
    "waitSync" 3 |_vm, _g, _x| OK;
    "getSyncParameter" 2 |vm, _g, x| Ok(n(match en(vm, x, 1)? { 0x9112 => 0x9116, 0x9113 => 0x9117, 0x9114 => 0x9119, _ => 0 }));
    "createTransformFeedback" 0 |vm, g, _x| create!(vm, g, "WebGLTransformFeedback", Thing::Feedback);
    "deleteTransformFeedback" 1 |vm, g, x| delete(vm, g, x);
    "isTransformFeedback" 1 |vm, g, x| { let i = obj(vm, g, x, 0)?; Ok(Value::bool(matches!(g.things.get(&i), Some(Thing::Feedback)))) };
    "bindTransformFeedback" 2 |vm, g, x| { let i = obj(vm, g, x, 1)?; g.targets.insert(0x8E22, i); OK };
    "beginTransformFeedback" 1 |vm, g, x| { g.feedback = Feedback { on: true, paused: false, mode: en(vm, x, 0)?, at: 0 }; OK };
    "endTransformFeedback" 0 |_vm, g, _x| { g.feedback.on = false; OK };
    "pauseTransformFeedback" 0 |_vm, g, _x| { g.feedback.paused = true; OK };
    "resumeTransformFeedback" 0 |_vm, g, _x| { g.feedback.paused = false; OK };
    "transformFeedbackVaryings" 3 |vm, g, x| {
        let (p, m) = (obj(vm, g, x, 0)?, en(vm, x, 2)?);
        let l = vm.list_from(arg(x, 1))?;
        let mut v = vec![];
        for s in l.iter() { v.push(vm.to_rust(*s)?); }
        if let Some(p) = g.prog_mut(p) { p.captures = (v, m); }
        OK
    };
    "getTransformFeedbackVarying" 2 |vm, g, x| {
        let (p, i) = (obj(vm, g, x, 0)?, size(vm, x, 1)?);
        match g.prog(p).and_then(|p| p.linked.as_ref()?.feedback.get(i)) { Some((n, t, _)) => Ok(info(vm, n, type_enum(t), 1)), None => { g.fail(VALUE); NULL } }
    };
    "bindBufferBase" 3 |vm, g, x| {
        let (t, i, b) = (en(vm, x, 0)?, size(vm, x, 1)?, obj(vm, g, x, 2)?);
        bind_buffer(g, t, b);
        let l = if t == 0x8A11 { &mut g.ubo } else { &mut g.tfo };
        match l.get_mut(i) { Some(l) => *l = (b, 0, 0), None => g.fail(VALUE) }
        OK
    };
    "bindBufferRange" 5 |vm, g, x| {
        let (t, i, b, o, s) = (en(vm, x, 0)?, size(vm, x, 1)?, obj(vm, g, x, 2)?, size(vm, x, 3)?, size(vm, x, 4)?);
        bind_buffer(g, t, b);
        let l = if t == 0x8A11 { &mut g.ubo } else { &mut g.tfo };
        match l.get_mut(i) { Some(l) => *l = (b, o, s), None => g.fail(VALUE) }
        OK
    };
    "getIndexedParameter" 2 |vm, g, x| {
        let (k, i) = (en(vm, x, 0)?, size(vm, x, 1)?);
        let v = if k >= 0x8C00 { g.tfo.get(i) } else { g.ubo.get(i) };
        let Some((b, o, s)) = v.copied() else { g.fail(VALUE); return NULL };
        Ok(match k { 0x8A28 | 0x8C8F => wrapped(g, b), 0x8A29 | 0x8C84 => n(o as u32), _ => n(s as u32) })
    };
    "getUniformBlockIndex" 2 |vm, g, x| {
        let (p, s) = (obj(vm, g, x, 0)?, sarg(vm, x, 1)?);
        let i = g.prog(p).and_then(|p| p.linked.as_ref()?.blocks.iter().position(|b| b.name == s));
        Ok(n(i.map_or(!0, |i| i as u32)))
    };
    "uniformBlockBinding" 3 |vm, g, x| {
        let (p, i, b) = (obj(vm, g, x, 0)?, size(vm, x, 1)?, size(vm, x, 2)?);
        match g.prog_mut(p).and_then(|p| p.linked.as_mut()?.blocks.get_mut(i)) { Some(k) if b < 72 => k.binding = b, _ => g.fail(VALUE) }
        OK
    };
    "getActiveUniformBlockName" 2 |vm, g, x| {
        let (p, i) = (obj(vm, g, x, 0)?, size(vm, x, 1)?);
        match g.prog(p).and_then(|p| p.linked.as_ref()?.blocks.get(i)) { Some(b) => Ok(vm.str(&b.name)), None => { g.fail(VALUE); NULL } }
    };
    "getActiveUniformBlockParameter" 3 |vm, g, x| {
        let (p, i, k) = (obj(vm, g, x, 0)?, size(vm, x, 1)?, en(vm, x, 2)?);
        let Some(l) = g.prog(p).and_then(|p| p.linked.as_ref()) else { return NULL };
        let Some(b) = l.blocks.get(i) else { g.fail(VALUE); return NULL };
        let of: Vec<u8> = l.uniforms.iter().enumerate().filter(|u| u.1.block.is_some_and(|b| b.0 == i)).flat_map(|u| (u.0 as u32).to_le_bytes()).collect();
        Ok(match k {
            0x8A3F => n(b.binding as u32),
            0x8A40 => n(b.size as u32),
            0x8A42 => n(of.len() as u32 / 4),
            0x8A43 => Value::obj(js::builtins::typed::new_typed(vm, js::object::Ty::U32, of)),
            0x8A44 => Value::bool(b.used[0]),
            _ => Value::bool(b.used[1]),
        })
    };
    "getUniformIndices" 2 |vm, g, x| {
        let p = obj(vm, g, x, 0)?;
        let l = vm.list_from(arg(x, 1))?;
        let mut v = vec![];
        for s in l.iter() {
            let s = vm.to_rust(*s)?;
            let i = g.prog(p).and_then(|p| p.linked.as_ref()?.uniforms.iter().position(|u| u.name == s || u.name.strip_suffix("[0]") == Some(&s)));
            v.push(n(i.map_or(!0, |i| i as u32)));
        }
        Ok(Value::obj(vm.new_array(v)))
    };
    "getActiveUniforms" 3 |vm, g, x| {
        let (p, k) = (obj(vm, g, x, 0)?, en(vm, x, 2)?);
        let v = words(vm, arg(x, 1), B::U)?;
        let Some(l) = g.prog(p).and_then(|p| p.linked.as_ref()) else { return NULL };
        let mut o = vec![];
        for i in v {
            let Some(u) = l.uniforms.get(i as usize) else { g.fail(VALUE); return NULL };
            let b = |f: fn(&(usize, usize, usize, usize, bool)) -> usize| Value::int(u.block.as_ref().map_or(-1, |b| f(b) as i32));
            o.push(match k {
                0x8A37 => n(type_enum(&u.ty)),
                0x8A38 => n(u.count as u32),
                0x8A3A => b(|b| b.0),
                0x8A3B => b(|b| b.1),
                0x8A3C => b(|b| b.2),
                0x8A3D => b(|b| b.3),
                _ => Value::bool(u.block.is_some_and(|b| b.4)),
            });
        }
        Ok(Value::obj(vm.new_array(o)))
    };
};
