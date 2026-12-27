// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! OpenGL ES's functions. Those that take numbers and give at most one are
//! called just as pages call them, from the list below; `gl.rs` does the
//! others.

use crate::Reply;
use std::ffi::{c_char, c_void};

/// A number of a script as a function takes it.
trait Arg {
    fn of(n: f64) -> Self;
}

impl Arg for i32 {
    fn of(n: f64) -> i32 {
        n as i64 as i32
    }
}
impl Arg for u32 {
    fn of(n: f64) -> u32 {
        n as i64 as u32
    }
}
impl Arg for u8 {
    fn of(n: f64) -> u8 {
        u8::from(n != 0.0)
    }
}
impl Arg for f32 {
    fn of(n: f64) -> f32 {
        n as f32
    }
}
impl Arg for isize {
    fn of(n: f64) -> isize {
        n as isize
    }
}
/// Where in a buffer something starts.
impl Arg for *const c_void {
    fn of(n: f64) -> *const c_void {
        n as usize as *const c_void
    }
}

trait Gives {
    fn reply(self) -> Reply;
}
impl Gives for () {
    fn reply(self) -> Reply {
        Reply::Nothing
    }
}
impl Gives for u32 {
    fn reply(self) -> Reply {
        Reply::Number(self.into())
    }
}
impl Gives for u8 {
    fn reply(self) -> Reply {
        Reply::Number(self.into())
    }
}

macro_rules! functions {
    (
        simple { $($name:ident $gl:literal ($($a:ident $t:ty),*) $(-> $r:ty)?;)* }
        special { $($sname:ident $sgl:literal ($($st:ty),*) $(-> $sr:ty)?;)* }
    ) => {
        #[allow(non_snake_case)]
        pub(crate) struct Functions {
            $(pub $name: Option<unsafe extern "system" fn($($t),*) $(-> $r)?>,)*
            $(pub $sname: Option<unsafe extern "system" fn($($st),*) $(-> $sr)?>,)*
        }
        /// The numbers of the calls that are in the list.
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy)]
        #[repr(u32)]
        pub(crate) enum Simple { $($name,)* Count }
        pub(crate) const SIMPLE: &[&str] = &[$(stringify!($name)),*];

        impl Functions {
            pub fn load(find: &dyn Fn(&str) -> *mut c_void) -> Functions {
                Functions {
                    $($name: {
                        let at = find($gl);
                        // SAFETY: OpenGL ES says that this is its type.
                        (!at.is_null()).then(|| unsafe { std::mem::transmute(at) })
                    },)*
                    $($sname: {
                        let at = find($sgl);
                        // SAFETY: as above.
                        (!at.is_null()).then(|| unsafe { std::mem::transmute(at) })
                    },)*
                }
            }

            /// Calls the one with this number. `None` if there is none.
            pub fn simple(&self, op: u32, n: &[f64]) -> Option<Reply> {
                let mut n = n.iter().copied();
                let mut next = || n.next().unwrap_or(0.0);
                match op {
                    $(x if x == Simple::$name as u32 => {
                        let f = self.$name?;
                        $(let $a = Arg::of(next());)*
                        // SAFETY: these take numbers only. Places in buffers
                        // are checked by ANGLE, or before by `gl.rs`.
                        Some(Gives::reply(unsafe { f($($a),*) }))
                    })*
                    _ => None,
                }
            }
        }
    };
}

type Ptr = *const c_void;
type Out = *mut c_void;
type Chars = *mut c_char;
type Text = *const c_char;

functions! {
simple {
    activeTexture "glActiveTexture"(a u32);
    attachShader "glAttachShader"(a u32, b u32);
    beginQuery "glBeginQuery"(a u32, b u32);
    beginTransformFeedback "glBeginTransformFeedback"(a u32);
    bindBuffer "glBindBuffer"(a u32, b u32);
    bindBufferBase "glBindBufferBase"(a u32, b u32, c u32);
    bindBufferRange "glBindBufferRange"(a u32, b u32, c u32, d isize, e isize);
    bindRenderbuffer "glBindRenderbuffer"(a u32, b u32);
    bindSampler "glBindSampler"(a u32, b u32);
    bindTexture "glBindTexture"(a u32, b u32);
    bindTransformFeedback "glBindTransformFeedback"(a u32, b u32);
    bindVertexArray "glBindVertexArray"(a u32);
    blendColor "glBlendColor"(a f32, b f32, c f32, d f32);
    blendEquation "glBlendEquation"(a u32);
    blendEquationSeparate "glBlendEquationSeparate"(a u32, b u32);
    blendFunc "glBlendFunc"(a u32, b u32);
    blendFuncSeparate "glBlendFuncSeparate"(a u32, b u32, c u32, d u32);
    checkFramebufferStatus "glCheckFramebufferStatus"(a u32) -> u32;
    clearColor "glClearColor"(a f32, b f32, c f32, d f32);
    clearDepth "glClearDepthf"(a f32);
    clearStencil "glClearStencil"(a i32);
    colorMask "glColorMask"(a u8, b u8, c u8, d u8);
    compileShader "glCompileShader"(a u32);
    copyBufferSubData "glCopyBufferSubData"(a u32, b u32, c isize, d isize, e isize);
    createProgram "glCreateProgram"() -> u32;
    createShader "glCreateShader"(a u32) -> u32;
    cullFace "glCullFace"(a u32);
    deleteProgram "glDeleteProgram"(a u32);
    deleteShader "glDeleteShader"(a u32);
    depthFunc "glDepthFunc"(a u32);
    depthMask "glDepthMask"(a u8);
    depthRange "glDepthRangef"(a f32, b f32);
    detachShader "glDetachShader"(a u32, b u32);
    disable "glDisable"(a u32);
    disableVertexAttribArray "glDisableVertexAttribArray"(a u32);
    enable "glEnable"(a u32);
    enableVertexAttribArray "glEnableVertexAttribArray"(a u32);
    endQuery "glEndQuery"(a u32);
    endTransformFeedback "glEndTransformFeedback"();
    finish "glFinish"();
    flush "glFlush"();
    frontFace "glFrontFace"(a u32);
    generateMipmap "glGenerateMipmap"(a u32);
    hint "glHint"(a u32, b u32);
    isBuffer "glIsBuffer"(a u32) -> u8;
    isEnabled "glIsEnabled"(a u32) -> u8;
    isFramebuffer "glIsFramebuffer"(a u32) -> u8;
    isProgram "glIsProgram"(a u32) -> u8;
    isQuery "glIsQuery"(a u32) -> u8;
    isRenderbuffer "glIsRenderbuffer"(a u32) -> u8;
    isSampler "glIsSampler"(a u32) -> u8;
    isShader "glIsShader"(a u32) -> u8;
    isTexture "glIsTexture"(a u32) -> u8;
    isTransformFeedback "glIsTransformFeedback"(a u32) -> u8;
    isVertexArray "glIsVertexArray"(a u32) -> u8;
    lineWidth "glLineWidth"(a f32);
    linkProgram "glLinkProgram"(a u32);
    pauseTransformFeedback "glPauseTransformFeedback"();
    polygonOffset "glPolygonOffset"(a f32, b f32);
    renderbufferStorage "glRenderbufferStorage"(a u32, b u32, c i32, d i32);
    renderbufferStorageMultisample "glRenderbufferStorageMultisample"(a u32, b i32, c u32, d i32, e i32);
    resumeTransformFeedback "glResumeTransformFeedback"();
    sampleCoverage "glSampleCoverage"(a f32, b u8);
    samplerParameterf "glSamplerParameterf"(a u32, b u32, c f32);
    samplerParameteri "glSamplerParameteri"(a u32, b u32, c i32);
    scissor "glScissor"(a i32, b i32, c i32, d i32);
    stencilFunc "glStencilFunc"(a u32, b i32, c u32);
    stencilFuncSeparate "glStencilFuncSeparate"(a u32, b u32, c i32, d u32);
    stencilMask "glStencilMask"(a u32);
    stencilMaskSeparate "glStencilMaskSeparate"(a u32, b u32);
    stencilOp "glStencilOp"(a u32, b u32, c u32);
    stencilOpSeparate "glStencilOpSeparate"(a u32, b u32, c u32, d u32);
    texParameterf "glTexParameterf"(a u32, b u32, c f32);
    texParameteri "glTexParameteri"(a u32, b u32, c i32);
    texStorage2D "glTexStorage2D"(a u32, b i32, c u32, d i32, e i32);
    texStorage3D "glTexStorage3D"(a u32, b i32, c u32, d i32, e i32, f i32);
    uniform1f "glUniform1f"(a i32, b f32);
    uniform2f "glUniform2f"(a i32, b f32, c f32);
    uniform3f "glUniform3f"(a i32, b f32, c f32, d f32);
    uniform4f "glUniform4f"(a i32, b f32, c f32, d f32, e f32);
    uniform1i "glUniform1i"(a i32, b i32);
    uniform2i "glUniform2i"(a i32, b i32, c i32);
    uniform3i "glUniform3i"(a i32, b i32, c i32, d i32);
    uniform4i "glUniform4i"(a i32, b i32, c i32, d i32, e i32);
    uniform1ui "glUniform1ui"(a i32, b u32);
    uniform2ui "glUniform2ui"(a i32, b u32, c u32);
    uniform3ui "glUniform3ui"(a i32, b u32, c u32, d u32);
    uniform4ui "glUniform4ui"(a i32, b u32, c u32, d u32, e u32);
    uniformBlockBinding "glUniformBlockBinding"(a u32, b u32, c u32);
    useProgram "glUseProgram"(a u32);
    validateProgram "glValidateProgram"(a u32);
    vertexAttrib1f "glVertexAttrib1f"(a u32, b f32);
    vertexAttrib2f "glVertexAttrib2f"(a u32, b f32, c f32);
    vertexAttrib3f "glVertexAttrib3f"(a u32, b f32, c f32, d f32);
    vertexAttrib4f "glVertexAttrib4f"(a u32, b f32, c f32, d f32, e f32);
    vertexAttribDivisor "glVertexAttribDivisor"(a u32, b u32);
    vertexAttribI4i "glVertexAttribI4i"(a u32, b i32, c i32, d i32, e i32);
    vertexAttribI4ui "glVertexAttribI4ui"(a u32, b u32, c u32, d u32, e u32);
    viewport "glViewport"(a i32, b i32, c i32, d i32);
    // These draw on what is bound, or read it: `gl.rs` calls them.
    clear "glClear"(a u32);
    framebufferRenderbuffer "glFramebufferRenderbuffer"(a u32, b u32, c u32, d u32);
    framebufferTexture2D "glFramebufferTexture2D"(a u32, b u32, c u32, d u32, e i32);
    framebufferTextureLayer "glFramebufferTextureLayer"(a u32, b u32, c u32, d i32, e i32);
    clearBufferfi "glClearBufferfi"(a u32, b i32, c f32, d i32);
    blitFramebuffer "glBlitFramebuffer"(a i32, b i32, c i32, d i32, e i32, f i32, g i32, h i32, i u32, j u32);
    copyTexImage2D "glCopyTexImage2D"(a u32, b i32, c u32, d i32, e i32, f i32, g i32, h i32);
    copyTexSubImage2D "glCopyTexSubImage2D"(a u32, b i32, c i32, d i32, e i32, f i32, g i32, h i32);
    copyTexSubImage3D "glCopyTexSubImage3D"(a u32, b i32, c i32, d i32, e i32, f i32, g i32, h i32, i i32);
    drawArrays "glDrawArrays"(a u32, b i32, c i32);
    drawArraysInstanced "glDrawArraysInstanced"(a u32, b i32, c i32, d i32);
    drawElements "glDrawElements"(a u32, b i32, c u32, d Ptr);
    drawElementsInstanced "glDrawElementsInstanced"(a u32, b i32, c u32, d Ptr, e i32);
    drawRangeElements "glDrawRangeElements"(a u32, b u32, c u32, d i32, e u32, f Ptr);
    vertexAttribPointer "glVertexAttribPointer"(a u32, b i32, c u32, d u8, e i32, f Ptr);
    vertexAttribIPointer "glVertexAttribIPointer"(a u32, b i32, c u32, d i32, e Ptr);
}
special {
    error "glGetError"() -> u32;
    bind_framebuffer "glBindFramebuffer"(u32, u32);
    draw_buffers "glDrawBuffers"(i32, *const u32);
    read_buffer "glReadBuffer"(u32);
    pixel_store "glPixelStorei"(u32, i32);
    shader_source "glShaderSource"(u32, i32, *const Text, *const i32);
    shader_log "glGetShaderInfoLog"(u32, i32, *mut i32, Chars);
    program_log "glGetProgramInfoLog"(u32, i32, *mut i32, Chars);
    shader_iv "glGetShaderiv"(u32, u32, *mut i32);
    program_iv "glGetProgramiv"(u32, u32, *mut i32);
    active_uniform "glGetActiveUniform"(u32, u32, i32, *mut i32, *mut i32, *mut u32, Chars);
    active_attrib "glGetActiveAttrib"(u32, u32, i32, *mut i32, *mut i32, *mut u32, Chars);
    varying "glGetTransformFeedbackVarying"(u32, u32, i32, *mut i32, *mut i32, *mut u32, Chars);
    varyings "glTransformFeedbackVaryings"(u32, i32, *const Text, u32);
    attrib_location "glGetAttribLocation"(u32, Text) -> i32;
    uniform_location "glGetUniformLocation"(u32, Text) -> i32;
    frag_location "glGetFragDataLocation"(u32, Text) -> i32;
    bind_attrib "glBindAttribLocation"(u32, u32, Text);
    uniform_fv "glGetUniformfv"(u32, i32, *mut f32);
    uniform_iv "glGetUniformiv"(u32, i32, *mut i32);
    uniform_uiv "glGetUniformuiv"(u32, i32, *mut u32);
    attrib_fv "glGetVertexAttribfv"(u32, u32, *mut f32);
    attrib_iv "glGetVertexAttribiv"(u32, u32, *mut i32);
    attrib_pointer "glGetVertexAttribPointerv"(u32, u32, *mut Out);
    integers "glGetIntegerv"(u32, *mut i32);
    floats "glGetFloatv"(u32, *mut f32);
    string "glGetString"(u32) -> *const c_char;
    request "glRequestExtensionANGLE"(Text);
    gen_buffers "glGenBuffers"(i32, *mut u32);
    gen_framebuffers "glGenFramebuffers"(i32, *mut u32);
    gen_renderbuffers "glGenRenderbuffers"(i32, *mut u32);
    gen_textures "glGenTextures"(i32, *mut u32);
    gen_queries "glGenQueries"(i32, *mut u32);
    gen_samplers "glGenSamplers"(i32, *mut u32);
    gen_feedbacks "glGenTransformFeedbacks"(i32, *mut u32);
    gen_arrays "glGenVertexArrays"(i32, *mut u32);
    delete_buffers "glDeleteBuffers"(i32, *const u32);
    delete_framebuffers "glDeleteFramebuffers"(i32, *const u32);
    delete_renderbuffers "glDeleteRenderbuffers"(i32, *const u32);
    delete_textures "glDeleteTextures"(i32, *const u32);
    delete_queries "glDeleteQueries"(i32, *const u32);
    delete_samplers "glDeleteSamplers"(i32, *const u32);
    delete_feedbacks "glDeleteTransformFeedbacks"(i32, *const u32);
    delete_arrays "glDeleteVertexArrays"(i32, *const u32);
    buffer_data "glBufferData"(u32, isize, Ptr, u32);
    buffer_sub "glBufferSubData"(u32, isize, isize, Ptr);
    map "glMapBufferRange"(u32, isize, isize, u32) -> Out;
    unmap "glUnmapBuffer"(u32) -> u8;
    tex_image_2d "glTexImage2D"(u32, i32, i32, i32, i32, i32, u32, u32, Ptr);
    tex_image_3d "glTexImage3D"(u32, i32, i32, i32, i32, i32, i32, u32, u32, Ptr);
    tex_sub_2d "glTexSubImage2D"(u32, i32, i32, i32, i32, i32, u32, u32, Ptr);
    tex_sub_3d "glTexSubImage3D"(u32, i32, i32, i32, i32, i32, i32, i32, u32, u32, Ptr);
    packed_2d "glCompressedTexImage2D"(u32, i32, u32, i32, i32, i32, i32, Ptr);
    packed_3d "glCompressedTexImage3D"(u32, i32, u32, i32, i32, i32, i32, i32, Ptr);
    packed_sub_2d "glCompressedTexSubImage2D"(u32, i32, i32, i32, i32, i32, u32, i32, Ptr);
    packed_sub_3d "glCompressedTexSubImage3D"(u32, i32, i32, i32, i32, i32, i32, i32, u32, i32, Ptr);
    read_pixels "glReadPixels"(i32, i32, i32, i32, u32, u32, Out);
    uniform1fv "glUniform1fv"(i32, i32, *const f32);
    uniform2fv "glUniform2fv"(i32, i32, *const f32);
    uniform3fv "glUniform3fv"(i32, i32, *const f32);
    uniform4fv "glUniform4fv"(i32, i32, *const f32);
    uniform1iv "glUniform1iv"(i32, i32, *const i32);
    uniform2iv "glUniform2iv"(i32, i32, *const i32);
    uniform3iv "glUniform3iv"(i32, i32, *const i32);
    uniform4iv "glUniform4iv"(i32, i32, *const i32);
    uniform1uiv "glUniform1uiv"(i32, i32, *const u32);
    uniform2uiv "glUniform2uiv"(i32, i32, *const u32);
    uniform3uiv "glUniform3uiv"(i32, i32, *const u32);
    uniform4uiv "glUniform4uiv"(i32, i32, *const u32);
    matrix2 "glUniformMatrix2fv"(i32, i32, u8, *const f32);
    matrix3 "glUniformMatrix3fv"(i32, i32, u8, *const f32);
    matrix4 "glUniformMatrix4fv"(i32, i32, u8, *const f32);
    matrix2x3 "glUniformMatrix2x3fv"(i32, i32, u8, *const f32);
    matrix3x2 "glUniformMatrix3x2fv"(i32, i32, u8, *const f32);
    matrix2x4 "glUniformMatrix2x4fv"(i32, i32, u8, *const f32);
    matrix4x2 "glUniformMatrix4x2fv"(i32, i32, u8, *const f32);
    matrix3x4 "glUniformMatrix3x4fv"(i32, i32, u8, *const f32);
    matrix4x3 "glUniformMatrix4x3fv"(i32, i32, u8, *const f32);
    precision "glGetShaderPrecisionFormat"(u32, u32, *mut i32, *mut i32);
    renderbuffer_iv "glGetRenderbufferParameteriv"(u32, u32, *mut i32);
    tex_parameter "glGetTexParameterfv"(u32, u32, *mut f32);
    attachment "glGetFramebufferAttachmentParameteriv"(u32, u32, u32, *mut i32);
    buffer_iv "glGetBufferParameteriv"(u32, u32, *mut i32);
    clear_fv "glClearBufferfv"(u32, i32, *const f32);
    clear_iv "glClearBufferiv"(u32, i32, *const i32);
    clear_uiv "glClearBufferuiv"(u32, i32, *const u32);
    uniform_indices "glGetUniformIndices"(u32, i32, *const Text, *mut u32);
    active_uniforms "glGetActiveUniformsiv"(u32, i32, *const u32, u32, *mut i32);
    block_index "glGetUniformBlockIndex"(u32, Text) -> u32;
    block_iv "glGetActiveUniformBlockiv"(u32, u32, u32, *mut i32);
    block_name "glGetActiveUniformBlockName"(u32, u32, i32, *mut i32, Chars);
    query_iv "glGetQueryiv"(u32, u32, *mut i32);
    query_uiv "glGetQueryObjectuiv"(u32, u32, *mut u32);
    sampler_fv "glGetSamplerParameterfv"(u32, u32, *mut f32);
    fence "glFenceSync"(u32, u32) -> Out;
    delete_sync "glDeleteSync"(Out);
    client_wait "glClientWaitSync"(Out, u32, u64) -> u32;
    sync_iv "glGetSynciv"(Out, u32, i32, *mut i32, *mut i32);
    invalidate "glInvalidateFramebuffer"(u32, i32, *const u32);
    indexed_64 "glGetInteger64i_v"(u32, u32, *mut i64);
    internal "glGetInternalformativ"(u32, u32, u32, i32, *mut i32);
}
}
