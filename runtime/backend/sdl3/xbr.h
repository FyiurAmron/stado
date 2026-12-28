/*
   Hyllian's xBR-lv2 multipass shader

   Copyright (C) 2011-2022 Hyllian - sergiogdb@gmail.com

   Permission is hereby granted, free of charge, to any person obtaining a copy
   of this software and associated documentation files (the "Software"), to deal
   in the Software without restriction, including without limitation the rights
   to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
   copies of the Software, and to permit persons to whom the Software is
   furnished to do so, subject to the following conditions:

   The above copyright notice and this permission notice shall be included in
   all copies or substantial portions of the Software.

   THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
   IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
   FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
   AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
   LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
   OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
   THE SOFTWARE.


   Incorporates some of the ideas from SABR shader. Thanks to Joshua Street.
*/

/* Adapted for SDL's OpenGL renderer from xbr-lv2-pass0.slang and
   xbr-lv2-pass1.slang in github.com/libretro/slang-shaders, with the default
   parameters. Changes: GLSL 1.30, texelFetch clamped to the picture, and
   variants for other parameter values removed. */
#include <SDL3/SDL.h>
#include <SDL3/SDL_opengl.h>

#define XBR_FUNCTIONS(F) \
    F(PFNGLCREATESHADERPROC, CreateShader) F(PFNGLSHADERSOURCEPROC, ShaderSource) \
    F(PFNGLCOMPILESHADERPROC, CompileShader) F(PFNGLCREATEPROGRAMPROC, CreateProgram) \
    F(PFNGLATTACHSHADERPROC, AttachShader) F(PFNGLLINKPROGRAMPROC, LinkProgram) \
    F(PFNGLDELETESHADERPROC, DeleteShader) F(PFNGLGETPROGRAMIVPROC, GetProgramiv) \
    F(PFNGLGETPROGRAMINFOLOGPROC, GetProgramInfoLog) F(PFNGLUSEPROGRAMPROC, UseProgram) \
    F(PFNGLGETUNIFORMLOCATIONPROC, GetUniformLocation) F(PFNGLUNIFORM1IPROC, Uniform1i) \
    F(PFNGLUNIFORM4FPROC, Uniform4f) F(PFNGLACTIVETEXTUREPROC, ActiveTexture) \
    F(PFNGLGENFRAMEBUFFERSPROC, GenFramebuffers) F(PFNGLBINDFRAMEBUFFERPROC, BindFramebuffer) \
    F(PFNGLFRAMEBUFFERTEXTURE2DPROC, FramebufferTexture2D) \
    F(PFNGLCHECKFRAMEBUFFERSTATUSPROC, CheckFramebufferStatus) \
    F(void (APIENTRY *)(GLenum), Begin) F(void (APIENTRY *)(void), End) \
    F(void (APIENTRY *)(GLfloat, GLfloat), Vertex2f) \
    F(void (APIENTRY *)(GLenum), Disable) \
    F(void (APIENTRY *)(GLenum, GLint *), GetIntegerv) \
    F(void (APIENTRY *)(GLsizei, GLuint *), GenTextures) \
    F(void (APIENTRY *)(GLenum, GLuint), BindTexture) \
    F(void (APIENTRY *)(GLenum, GLenum, GLint), TexParameteri) \
    F(void (APIENTRY *)(GLenum, GLint, GLint, GLsizei, GLsizei, GLint, GLenum, GLenum, \
                        const void *), TexImage2D) \
    F(void (APIENTRY *)(GLint, GLint, GLsizei, GLsizei), Viewport)

static struct {
#define F(type, name) __typeof__(type) name;
    XBR_FUNCTIONS(F)
#undef F
    GLuint detect, blend, info, target;
    GLint view;
    int width, height;
} xbr;

static const char xbr_vertex[] = "#version 130\nvoid main() { gl_Position = gl_Vertex; }\n";

/* Pass 0 runs once per source pixel and packs the edge rules into bits. */
static const char xbr_detect[] =
    "#version 130\n"
    "uniform sampler2D Source;\n"
    "vec3 at(ivec2 p)\n"
    "{\n"
    "    return texelFetch(Source, clamp(p, ivec2(0), textureSize(Source, 0) - 1), 0).rgb;\n"
    "}\n"
    "float dist(vec3 A, vec3 B)\n"
    "{\n"
    "    return dot(abs(A - B), vec3(0.2627, 0.6780, 0.0593));\n"
    "}\n"
    "vec4 dist4(mat4x3 A, mat4x3 B)\n"
    "{\n"
    "    return vec4(dist(A[0], B[0]), dist(A[1], B[1]), dist(A[2], B[2]), dist(A[3], B[3]));\n"
    "}\n"
    "// Distance below which colors count as equal.\n"
    "vec4 eq(mat4x3 A, mat4x3 B) { return step(dist4(A, B), vec4(0.26)); }\n"
    "vec4 neq(mat4x3 A, mat4x3 B) { return vec4(1.0) - eq(A, B); }\n"
    "vec4 diff(vec4 A, vec4 B) { return vec4(notEqual(A, B)); }\n"
    "vec4 weighted_distance(mat4x3 a, mat4x3 b, mat4x3 c, mat4x3 d,\n"
    "                       mat4x3 e, mat4x3 f, mat4x3 g, mat4x3 h)\n"
    "{\n"
    "    return (dist4(a, b) + dist4(a, c)) * (dist4(d, e) + dist4(d, f)) + 5.0 * dist4(g, h);\n"
    "}\n"
    "void main()\n"
    "{\n"
    "    //    A1 B1 C1\n"
    "    // A0  A  B  C C4\n"
    "    // D0  D  E  F F4\n"
    "    // G0  G  H  I I4\n"
    "    //    G5 H5 I5\n"
    "    ivec2 p = ivec2(gl_FragCoord.xy);\n"
    "    vec3 A1 = at(p + ivec2(-1, -2)), B1 = at(p + ivec2(0, -2)), C1 = at(p + ivec2(1, -2));\n"
    "    vec3 A = at(p + ivec2(-1, -1)), B = at(p + ivec2(0, -1)), C = at(p + ivec2(1, -1));\n"
    "    vec3 D = at(p + ivec2(-1, 0)), E = at(p), F = at(p + ivec2(1, 0));\n"
    "    vec3 G = at(p + ivec2(-1, 1)), H = at(p + ivec2(0, 1)), I = at(p + ivec2(1, 1));\n"
    "    vec3 G5 = at(p + ivec2(-1, 2)), H5 = at(p + ivec2(0, 2)), I5 = at(p + ivec2(1, 2));\n"
    "    vec3 A0 = at(p + ivec2(-2, -1)), D0 = at(p + ivec2(-2, 0)), G0 = at(p + ivec2(-2, 1));\n"
    "    vec3 C4 = at(p + ivec2(2, -1)), F4 = at(p + ivec2(2, 0)), I4 = at(p + ivec2(2, 1));\n"
    "    mat4x3 b = mat4x3(B, D, H, F), c = mat4x3(C, A, G, I);\n"
    "    mat4x3 d = mat4x3(D, H, F, B), e = mat4x3(E, E, E, E);\n"
    "    mat4x3 f = mat4x3(F, B, D, H), g = mat4x3(G, I, C, A);\n"
    "    mat4x3 h = mat4x3(H, F, B, D), i = mat4x3(I, C, A, G);\n"
    "    mat4x3 i4 = mat4x3(I4, C1, A0, G5), i5 = mat4x3(I5, C4, A1, G0);\n"
    "    mat4x3 h5 = mat4x3(H5, F4, B1, D0), f4 = mat4x3(F4, B1, D0, H5);\n"
    "    const vec3 v2f = vec3(65536.0, 256.0, 1.0);\n"
    "    vec4 b_ = v2f * b, c_ = v2f * c, e_ = v2f * e;\n"
    "    vec4 d_ = b_.yzwx, f_ = b_.wxyz, g_ = c_.zwxy, h_ = b_.zwxy;\n"
    "    // Interpolation restrictions.\n"
    "    vec4 irlv0 = diff(e_, f_) * diff(e_, h_);\n"
    "    vec4 irlv1 = clamp(irlv0 * (neq(f, b) * neq(f, c) + neq(h, d) * neq(h, g) +\n"
    "                                eq(e, i) * (neq(f, f4) * neq(f, i4) + neq(h, h5) * neq(h, i5)) +\n"
    "                                eq(e, g) + eq(e, c)), 0.0, 1.0);\n"
    "    vec4 irlv2l = diff(e_, g_) * diff(d_, g_);\n"
    "    vec4 irlv2u = diff(e_, c_) * diff(b_, c_);\n"
    "    vec4 wd1 = weighted_distance(e, c, g, i, h5, f4, h, f);\n"
    "    vec4 wd2 = weighted_distance(h, d, i5, f, i4, b, e, i);\n"
    "    vec4 d_fg = dist4(f, g), d_hc = dist4(h, c);\n"
    "    // Edge detection rules: plain, left and up.\n"
    "    vec4 edri = step(wd1, wd2) * irlv0;\n"
    "    vec4 edr = vec4(lessThan(wd1, wd2)) * irlv1 * (1.0 - edri.yzwx * edri.wxyz);\n"
    "    vec4 edr_l = step(2.4 * d_fg, d_hc) * irlv2l * edr * ((1.0 - edri.yzwx) * eq(e, c));\n"
    "    vec4 edr_u = step(2.4 * d_hc, d_fg) * irlv2u * edr * ((1.0 - edri.wxyz) * eq(e, g));\n"
    "    vec4 px = step(dist4(e, f), dist4(e, h));\n"
    "    vec4 info = vec4(1.0, 2.0, 4.0, 8.0) * mat4(edr, edr_l, edr_u, edri);\n"
    "    info.z += dot(vec4(16.0, 32.0, 64.0, 128.0), px);\n"
    "    gl_FragColor = info / 255.0;\n"
    "}\n";

/* Pass 1 runs once per output pixel and blends along those edges. */
static const char xbr_blend[] =
    "#version 130\n"
    "uniform sampler2D Source;\n"
    "vec3 at(ivec2 p)\n"
    "{\n"
    "    return texelFetch(Source, clamp(p, ivec2(0), textureSize(Source, 0) - 1), 0).rgb;\n"
    "}\n"
    "float dist(vec3 A, vec3 B)\n"
    "{\n"
    "    return dot(abs(A - B), vec3(0.2627, 0.6780, 0.0593));\n"
    "}\n"
    "vec4 dist4(mat4x3 A, mat4x3 B)\n"
    "{\n"
    "    return vec4(dist(A[0], B[0]), dist(A[1], B[1]), dist(A[2], B[2]), dist(A[3], B[3]));\n"
    "}\n"
    "uniform sampler2D Info;\n"
    "uniform vec4 View; // left, top from below, width, height\n"
    "vec4 bits(float i) { return mod(floor(i / vec4(1.0, 2.0, 4.0, 8.0)), 2.0); }\n"
    "void main()\n"
    "{\n"
    "    vec2 size = vec2(textureSize(Source, 0));\n"
    "    vec2 pos = vec2(gl_FragCoord.x - View.x, View.y - gl_FragCoord.y) / View.zw * size;\n"
    "    vec2 fp = fract(pos);\n"
    "    ivec2 p = ivec2(pos);\n"
    "    float aa = 2.0 * size.x / View.z;\n"
    "    vec3 B = at(p + ivec2(0, -1)), D = at(p + ivec2(-1, 0)), E = at(p);\n"
    "    vec3 F = at(p + ivec2(1, 0)), H = at(p + ivec2(0, 1));\n"
    "    // Lines below which interpolation occurs.\n"
    "    const vec4 Ao = vec4(1.0, -1.0, -1.0, 1.0);\n"
    "    vec4 fx = Ao * fp.y + vec4(1.0, 1.0, -1.0, -1.0) * fp.x - vec4(1.5, 0.5, -0.5, 0.5);\n"
    "    vec4 fx_l = Ao * fp.y + vec4(0.5, 2.0, -0.5, -2.0) * fp.x - vec4(1.0, 1.0, -0.5, 0.0);\n"
    "    vec4 fx_u = Ao * fp.y + vec4(2.0, 0.5, -2.0, -0.5) * fp.x - vec4(2.0, 0.0, -1.0, 0.5);\n"
    "    vec4 deltaL = vec4(0.5, 1.0, 0.5, 1.0) * aa;\n"
    "    vec4 i = floor(texelFetch(Info, p, 0) * 255.0 + 0.5);\n"
    "    vec4 px = bits(floor(i.z / 16.0));\n"
    "    vec4 fx45 = bits(i.x) * clamp(0.5 + fx / aa, 0.0, 1.0);\n"
    "    vec4 fx30 = bits(i.y) * clamp(0.5 + fx_l / deltaL, 0.0, 1.0);\n"
    "    vec4 fx60 = bits(i.z) * clamp(0.5 + fx_u / deltaL.yxwz, 0.0, 1.0);\n"
    "    vec4 fx45i = bits(i.w) * clamp(0.5 + (fx - 0.25) / aa, 0.0, 1.0);\n"
    "    vec4 most = max(max(fx30, fx60), max(fx45, fx45i));\n"
    "    vec3 res1 = mix(E, mix(H, F, px.x), most.x);\n"
    "    vec3 res2 = mix(E, mix(B, D, px.z), most.z);\n"
    "    vec3 res1a = mix(res1, res2, step(dist(E, res1), dist(E, res2)));\n"
    "    res1 = mix(E, mix(F, B, px.y), most.y);\n"
    "    res2 = mix(E, mix(D, H, px.w), most.w);\n"
    "    vec3 res1b = mix(res1, res2, step(dist(E, res1), dist(E, res2)));\n"
    "    gl_FragColor = vec4(mix(res1a, res1b, step(dist(E, res1a), dist(E, res1b))), 1.0);\n"
    "}\n";

static GLuint xbr_program(const char *fragment)
{
    const char *sources[] = {xbr_vertex, fragment};
    GLuint program = xbr.CreateProgram();
    for (int i = 0; i < 2; ++i) {
        GLuint shader = xbr.CreateShader(i ? GL_FRAGMENT_SHADER : GL_VERTEX_SHADER);
        xbr.ShaderSource(shader, 1, &sources[i], NULL);
        xbr.CompileShader(shader);
        xbr.AttachShader(program, shader);
        xbr.DeleteShader(shader);
    }
    xbr.LinkProgram(program);
    GLint linked = 0;
    xbr.GetProgramiv(program, GL_LINK_STATUS, &linked);
    if (linked)
        return program;
    char log[512] = "";
    xbr.GetProgramInfoLog(program, sizeof log, NULL, log);
    SDL_SetError("xBR shader: %s", log);
    return 0;
}

/* Needs a renderer created with SDL_HINT_RENDER_DRIVER "opengl". Return
   false, with SDL_GetError() set, if the filter cannot run. */
static bool xbr_init(SDL_Renderer *renderer)
{
    const char *name = SDL_GetRendererName(renderer);
    if (!name || SDL_strcmp(name, "opengl"))
        return SDL_SetError("xBR needs the OpenGL renderer");
#define F(type, name) \
    if (!(xbr.name = (__typeof__(type))SDL_GL_GetProcAddress("gl" #name))) \
        return SDL_SetError("xBR needs OpenGL 3.0 (gl" #name ")");
    XBR_FUNCTIONS(F)
#undef F
    SDL_FlushRenderer(renderer);
    if (!(xbr.detect = xbr_program(xbr_detect)) || !(xbr.blend = xbr_program(xbr_blend)))
        return false;
    xbr.UseProgram(xbr.blend);
    xbr.Uniform1i(xbr.GetUniformLocation(xbr.blend, "Info"), 1);
    xbr.view = xbr.GetUniformLocation(xbr.blend, "View");
    xbr.UseProgram(0);
    xbr.GenTextures(1, &xbr.info);
    xbr.GenFramebuffers(1, &xbr.target);
    xbr.width = xbr.height = 0;
    return true;
}

static void xbr_pass(GLuint program)
{
    xbr.UseProgram(program);
    xbr.Begin(GL_TRIANGLES); /* covers the viewport */
    xbr.Vertex2f(-1, -1);
    xbr.Vertex2f(3, -1);
    xbr.Vertex2f(-1, 3);
    xbr.End();
}

/* Draw the texture into `view`, in output pixels from the top left. */
static bool xbr_draw(SDL_Renderer *renderer, SDL_Texture *source, const SDL_FRect *view)
{
    SDL_PropertiesID p = SDL_GetTextureProperties(source);
    GLuint texture = SDL_GetNumberProperty(p, SDL_PROP_TEXTURE_OPENGL_TEXTURE_NUMBER, 0);
    int width, height;
    if (!texture || SDL_GetNumberProperty(p, SDL_PROP_TEXTURE_OPENGL_TEXTURE_TARGET_NUMBER,
                                          GL_TEXTURE_2D) != GL_TEXTURE_2D ||
        !SDL_GetRenderOutputSize(renderer, &width, &height))
        return false;
    /* This also makes SDL set up its own state again afterwards. */
    SDL_FlushRenderer(renderer);
    GLint screen = 0;
    xbr.GetIntegerv(GL_FRAMEBUFFER_BINDING, &screen);
    xbr.Disable(GL_BLEND);
    xbr.Disable(GL_SCISSOR_TEST);
    xbr.BindFramebuffer(GL_FRAMEBUFFER, xbr.target);
    if (xbr.width != source->w || xbr.height != source->h) {
        xbr.ActiveTexture(GL_TEXTURE0);
        xbr.BindTexture(GL_TEXTURE_2D, xbr.info);
        xbr.TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
        xbr.TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
        xbr.TexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, source->w, source->h, 0, GL_RGBA,
                       GL_UNSIGNED_BYTE, NULL);
        xbr.FramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D,
                                 xbr.info, 0);
        xbr.width = source->w;
        xbr.height = source->h;
    }
    bool ready = xbr.CheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE;
    if (ready) {
        xbr.ActiveTexture(GL_TEXTURE1);
        xbr.BindTexture(GL_TEXTURE_2D, 0);
        xbr.ActiveTexture(GL_TEXTURE0);
        xbr.BindTexture(GL_TEXTURE_2D, texture);
        xbr.Viewport(0, 0, source->w, source->h);
        xbr_pass(xbr.detect);

        xbr.BindFramebuffer(GL_FRAMEBUFFER, screen);
        xbr.ActiveTexture(GL_TEXTURE1);
        xbr.BindTexture(GL_TEXTURE_2D, xbr.info);
        int x = SDL_lroundf(view->x), y = SDL_lroundf(view->y);
        int w = SDL_lroundf(view->w), h = SDL_lroundf(view->h);
        xbr.Viewport(x, height - y - h, w, h);
        xbr.UseProgram(xbr.blend);
        xbr.Uniform4f(xbr.view, x, height - y, w, h);
        xbr_pass(xbr.blend);
        xbr.BindTexture(GL_TEXTURE_2D, 0);
    }
    xbr.BindFramebuffer(GL_FRAMEBUFFER, screen);
    xbr.ActiveTexture(GL_TEXTURE0);
    xbr.BindTexture(GL_TEXTURE_2D, 0);
    xbr.UseProgram(0);
    return ready;
}
