#include "yap_gfx.hpp"

#include <algorithm>
#include <cmath>
#include <iterator>

namespace yap::gfx
{
namespace
{
#include "yap_font_data.inc"

struct EmojiInfo
{
    std::uint32_t codepoint;
    std::uint32_t offset;
};
#include "yap_emoji_data.inc"

const EmojiInfo *find_emoji(std::uint32_t codepoint)
{
    const auto end = std::end(k_emoji);
    const auto found = std::lower_bound(std::begin(k_emoji), end, codepoint,
                                        [](const EmojiInfo &e, std::uint32_t cp) { return e.codepoint < cp; });
    return found != end && found->codepoint == codepoint ? found : nullptr;
}

int emoji_size(const FontFace &face)
{
    return face.size + face.size / 6;
}

inline std::uint32_t to_pixel(Col color)
{
    return 0xff000000u | ((color & 0xffu) << 16) | (color & 0xff00u) | ((color >> 16) & 0xffu);
}

inline std::uint32_t blend_pixel(std::uint32_t dst, Col color, int alpha)
{
    const int dr = static_cast<int>(dst & 0xffu);
    const int dg = static_cast<int>((dst >> 8) & 0xffu);
    const int db = static_cast<int>((dst >> 16) & 0xffu);
    const int sr = static_cast<int>((color >> 16) & 0xffu);
    const int sg = static_cast<int>((color >> 8) & 0xffu);
    const int sb = static_cast<int>(color & 0xffu);
    const int r = dr + ((sr - dr) * alpha + 127) / 255;
    const int g = dg + ((sg - dg) * alpha + 127) / 255;
    const int b = db + ((sb - db) * alpha + 127) / 255;
    return 0xff000000u | (static_cast<std::uint32_t>(b) << 16) |
           (static_cast<std::uint32_t>(g) << 8) | static_cast<std::uint32_t>(r);
}

inline float clamp01(float value)
{
    return value < 0.0f ? 0.0f : value > 1.0f ? 1.0f : value;
}

// Coverage of pixel (px, py), measured from a box's top-left corner, by a
// rounded box of size w x h and corner radius r.
float rbox_coverage(float px, float py, float w, float h, float r)
{
    if (r <= 0.0f)
    {
        return (px >= 0.0f && py >= 0.0f && px < w && py < h) ? 1.0f : 0.0f;
    }
    const float cx = std::clamp(px, r, w - r);
    const float cy = std::clamp(py, r, h - r);
    const float dx = px - cx;
    const float dy = py - cy;
    if (px < 0.0f || py < 0.0f || px > w || py > h)
    {
        return 0.0f;
    }
    if (dx == 0.0f && dy == 0.0f)
    {
        return 1.0f;
    }
    return clamp01(r - std::sqrt(dx * dx + dy * dy) + 0.5f);
}

const GlyphInfo *find_glyph(const FontFace &face, std::uint32_t codepoint)
{
    unsigned low = 0;
    unsigned high = face.count;
    while (low < high)
    {
        const unsigned mid = (low + high) / 2;
        if (face.glyphs[mid].codepoint < codepoint)
        {
            low = mid + 1;
        }
        else
        {
            high = mid;
        }
    }
    if (low < face.count && face.glyphs[low].codepoint == codepoint)
    {
        return &face.glyphs[low];
    }
    return nullptr;
}

bool zero_width(std::uint32_t codepoint)
{
    return codepoint == 0x200d || codepoint == 0x200b || (codepoint >= 0xfe00 && codepoint <= 0xfe0f) ||
           (codepoint >= 0x1f3fb && codepoint <= 0x1f3ff) || codepoint == 0x20e3 ||
           (codepoint >= 0xe0020 && codepoint <= 0xe007f);
}

std::uint32_t display_codepoint(std::uint32_t codepoint)
{
    switch (codepoint)
    {
    case '\t':
        return ' ';
    case 0x00a0:
        return ' ';
    default:
        return codepoint;
    }
}

// Width in 26.6 of a codepoint drawn with the face.
int advance_of(const FontFace &face, std::uint32_t codepoint)
{
    codepoint = display_codepoint(codepoint);
    if (zero_width(codepoint) || codepoint == '\n' || codepoint == '\r')
    {
        return 0;
    }
    if (const GlyphInfo *glyph = find_glyph(face, codepoint))
    {
        return glyph->advance;
    }
    if (find_emoji(codepoint) != nullptr)
    {
        return (emoji_size(face) + face.size / 7) * 64;
    }
    return (face.size * 64 * 7) / 10; // placeholder box
}
} // namespace

const FontFace &face(Font font)
{
    switch (font)
    {
    case Font::Small:
        return k_small;
    case Font::Body:
        return k_body;
    case Font::BodyBold:
        return k_body_bold;
    case Font::Title:
        return k_title;
    case Font::Heading:
        return k_heading;
    case Font::Display:
        return k_display;
    }
    return k_body;
}

int line_height(Font font)
{
    const FontFace &f = face(font);
    return f.ascent + f.descent;
}

std::uint32_t next_codepoint(std::string_view utf8, std::size_t &index)
{
    const auto byte = [&](std::size_t at) { return static_cast<unsigned char>(utf8[at]); };
    const unsigned char first = byte(index++);
    if (first < 0x80)
    {
        return first;
    }
    int extra = 0;
    std::uint32_t value = 0;
    if ((first & 0xe0) == 0xc0)
    {
        extra = 1;
        value = first & 0x1f;
    }
    else if ((first & 0xf0) == 0xe0)
    {
        extra = 2;
        value = first & 0x0f;
    }
    else if ((first & 0xf8) == 0xf0)
    {
        extra = 3;
        value = first & 0x07;
    }
    else
    {
        return 0xfffd;
    }
    for (int i = 0; i < extra; ++i)
    {
        if (index >= utf8.size() || (byte(index) & 0xc0) != 0x80)
        {
            return 0xfffd;
        }
        value = (value << 6) | (byte(index++) & 0x3f);
    }
    return value;
}

Col mix(Col a, Col b, int t)
{
    const auto channel = [&](int shift) {
        const int x = static_cast<int>((a >> shift) & 0xffu);
        const int y = static_cast<int>((b >> shift) & 0xffu);
        return static_cast<Col>(x + ((y - x) * t + 127) / 255) << shift;
    };
    return channel(16) | channel(8) | channel(0);
}

Surface::Surface() : px_(static_cast<std::size_t>(kWidth) * kHeight, 0xff000000u)
{
    clip_ = {0, 0, kWidth, kHeight};
}

void Surface::push_clip(Rect rect)
{
    clips_.push_back(clip_);
    const int x0 = std::max(clip_.x, rect.x);
    const int y0 = std::max(clip_.y, rect.y);
    const int x1 = std::min(clip_.x + clip_.w, rect.x + rect.w);
    const int y1 = std::min(clip_.y + clip_.h, rect.y + rect.h);
    clip_ = {x0, y0, std::max(0, x1 - x0), std::max(0, y1 - y0)};
}

void Surface::pop_clip()
{
    if (!clips_.empty())
    {
        clip_ = clips_.back();
        clips_.pop_back();
    }
}

bool Surface::clipped(int &x0, int &y0, int &x1, int &y1) const
{
    x0 = std::max(x0, clip_.x);
    y0 = std::max(y0, clip_.y);
    x1 = std::min(x1, clip_.x + clip_.w);
    y1 = std::min(y1, clip_.y + clip_.h);
    return x0 >= x1 || y0 >= y1;
}

void Surface::blend(int x, int y, Col color, int alpha)
{
    if (alpha <= 0 || x < clip_.x || y < clip_.y || x >= clip_.x + clip_.w || y >= clip_.y + clip_.h)
    {
        return;
    }
    std::uint32_t &dst = px_[static_cast<std::size_t>(y) * kWidth + x];
    dst = alpha >= 255 ? to_pixel(color) : blend_pixel(dst, color, alpha);
}

void Surface::clear(Col color)
{
    std::fill(px_.begin(), px_.end(), to_pixel(color));
}

void Surface::fill(int x, int y, int w, int h, Col color, int alpha)
{
    int x0 = x;
    int y0 = y;
    int x1 = x + w;
    int y1 = y + h;
    if (alpha <= 0 || clipped(x0, y0, x1, y1))
    {
        return;
    }
    const std::uint32_t solid = to_pixel(color);
    for (int row = y0; row < y1; ++row)
    {
        std::uint32_t *line = &px_[static_cast<std::size_t>(row) * kWidth];
        if (alpha >= 255)
        {
            std::fill(line + x0, line + x1, solid);
        }
        else
        {
            for (int column = x0; column < x1; ++column)
            {
                line[column] = blend_pixel(line[column], color, alpha);
            }
        }
    }
}

void Surface::vgradient(int x, int y, int w, int h, Col top, Col bottom, int alpha)
{
    for (int row = 0; row < h; ++row)
    {
        fill(x, y + row, w, 1, mix(top, bottom, h <= 1 ? 0 : row * 255 / (h - 1)), alpha);
    }
}

void Surface::hgradient(int x, int y, int w, int h, Col left, Col right, int alpha)
{
    for (int column = 0; column < w; ++column)
    {
        fill(x + column, y, 1, h, mix(left, right, w <= 1 ? 0 : column * 255 / (w - 1)), alpha);
    }
}

void Surface::rrect(int x, int y, int w, int h, int radius, Col color, int alpha)
{
    if (w <= 0 || h <= 0)
    {
        return;
    }
    const int r = std::max(0, std::min(radius, std::min(w, h) / 2));
    if (r == 0)
    {
        fill(x, y, w, h, color, alpha);
        return;
    }
    fill(x, y + r, w, h - 2 * r, color, alpha);
    for (int j = 0; j < r; ++j)
    {
        for (int pass = 0; pass < 2; ++pass)
        {
            const int row = pass == 0 ? j : h - 1 - j;
            const float py = static_cast<float>(row) + 0.5f;
            fill(x + r, y + row, w - 2 * r, 1, color, alpha);
            for (int i = 0; i < r; ++i)
            {
                const float left = rbox_coverage(static_cast<float>(i) + 0.5f, py, static_cast<float>(w),
                                                 static_cast<float>(h), static_cast<float>(r));
                if (left > 0.0f)
                {
                    const int a = static_cast<int>(left * static_cast<float>(alpha) + 0.5f);
                    blend(x + i, y + row, color, a);
                    blend(x + w - 1 - i, y + row, color, a);
                }
            }
        }
    }
}

void Surface::rrect_outline(int x, int y, int w, int h, int radius, int thickness, Col color,
                            int alpha)
{
    if (w <= 0 || h <= 0 || thickness <= 0)
    {
        return;
    }
    const float r = static_cast<float>(std::max(0, std::min(radius, std::min(w, h) / 2)));
    const float t = static_cast<float>(thickness);
    const int band = static_cast<int>(r) + thickness + 1;
    for (int row = 0; row < h; ++row)
    {
        const bool middle = row >= band && row < h - band;
        const float py = static_cast<float>(row) + 0.5f;
        for (int column = 0; column < w; ++column)
        {
            if (middle && column >= thickness && column < w - thickness)
            {
                column = w - thickness - 1;
                continue;
            }
            const float px = static_cast<float>(column) + 0.5f;
            const float outer = rbox_coverage(px, py, static_cast<float>(w), static_cast<float>(h), r);
            const float inner = rbox_coverage(px - t, py - t, static_cast<float>(w) - 2 * t,
                                              static_cast<float>(h) - 2 * t, std::max(0.0f, r - t));
            const float coverage = clamp01(outer - inner);
            if (coverage > 0.0f)
            {
                blend(x + column, y + row, color, static_cast<int>(coverage * static_cast<float>(alpha) + 0.5f));
            }
        }
    }
}

void Surface::shadow(int x, int y, int w, int h, int radius, int blur, int alpha)
{
    if (blur <= 0)
    {
        return;
    }
    const float r = static_cast<float>(std::min(radius, std::min(w, h) / 2));
    const float fb = static_cast<float>(blur);
    for (int row = -blur; row < h + blur; ++row)
    {
        const bool inside_rows = row >= static_cast<int>(r) && row < h - static_cast<int>(r);
        for (int column = -blur; column < w + blur; ++column)
        {
            if (inside_rows && column >= 0 && column < w)
            {
                column = w - 1;
                continue;
            }
            const float px = static_cast<float>(column) + 0.5f;
            const float py = static_cast<float>(row) + 0.5f;
            const float cx = std::clamp(px, r, static_cast<float>(w) - r);
            const float cy = std::clamp(py, r, static_cast<float>(h) - r);
            const float distance = std::sqrt((px - cx) * (px - cx) + (py - cy) * (py - cy)) - r;
            if (distance <= 0.0f || distance >= fb)
            {
                continue;
            }
            const float fade = 1.0f - distance / fb;
            blend(x + column, y + row, 0x000000,
                  static_cast<int>(fade * fade * static_cast<float>(alpha)));
        }
    }
}

void Surface::circle(float cx, float cy, float r, Col color, int alpha)
{
    int x0 = static_cast<int>(std::floor(cx - r - 1));
    int y0 = static_cast<int>(std::floor(cy - r - 1));
    int x1 = static_cast<int>(std::ceil(cx + r + 1));
    int y1 = static_cast<int>(std::ceil(cy + r + 1));
    if (clipped(x0, y0, x1, y1))
    {
        return;
    }
    for (int row = y0; row < y1; ++row)
    {
        const float dy = static_cast<float>(row) + 0.5f - cy;
        for (int column = x0; column < x1; ++column)
        {
            const float dx = static_cast<float>(column) + 0.5f - cx;
            const float coverage = clamp01(r - std::sqrt(dx * dx + dy * dy) + 0.5f);
            if (coverage > 0.0f)
            {
                blend(column, row, color, static_cast<int>(coverage * static_cast<float>(alpha) + 0.5f));
            }
        }
    }
}

void Surface::ring(float cx, float cy, float r, float thickness, Col color, int alpha)
{
    int x0 = static_cast<int>(std::floor(cx - r - 1));
    int y0 = static_cast<int>(std::floor(cy - r - 1));
    int x1 = static_cast<int>(std::ceil(cx + r + 1));
    int y1 = static_cast<int>(std::ceil(cy + r + 1));
    if (clipped(x0, y0, x1, y1))
    {
        return;
    }
    const float inner = r - thickness;
    for (int row = y0; row < y1; ++row)
    {
        const float dy = static_cast<float>(row) + 0.5f - cy;
        for (int column = x0; column < x1; ++column)
        {
            const float dx = static_cast<float>(column) + 0.5f - cx;
            const float d = std::sqrt(dx * dx + dy * dy);
            const float coverage = clamp01(std::min(r - d, d - inner) + 0.5f);
            if (coverage > 0.0f)
            {
                blend(column, row, color, static_cast<int>(coverage * static_cast<float>(alpha) + 0.5f));
            }
        }
    }
}

void Surface::line(float ax, float ay, float bx, float by, float thickness, Col color, int alpha)
{
    const float half = thickness / 2.0f;
    int x0 = static_cast<int>(std::floor(std::min(ax, bx) - half - 1));
    int y0 = static_cast<int>(std::floor(std::min(ay, by) - half - 1));
    int x1 = static_cast<int>(std::ceil(std::max(ax, bx) + half + 1));
    int y1 = static_cast<int>(std::ceil(std::max(ay, by) + half + 1));
    if (clipped(x0, y0, x1, y1))
    {
        return;
    }
    const float vx = bx - ax;
    const float vy = by - ay;
    const float length = vx * vx + vy * vy;
    for (int row = y0; row < y1; ++row)
    {
        for (int column = x0; column < x1; ++column)
        {
            const float px = static_cast<float>(column) + 0.5f - ax;
            const float py = static_cast<float>(row) + 0.5f - ay;
            const float t = length > 0.0f ? clamp01((px * vx + py * vy) / length) : 0.0f;
            const float dx = px - vx * t;
            const float dy = py - vy * t;
            const float coverage = clamp01(half - std::sqrt(dx * dx + dy * dy) + 0.5f);
            if (coverage > 0.0f)
            {
                blend(column, row, color, static_cast<int>(coverage * static_cast<float>(alpha) + 0.5f));
            }
        }
    }
}

void Surface::image(const Image &source, int x, int y, int w, int h, Mask mask, int radius, int alpha)
{
    if (source.w <= 0 || source.h <= 0 || w <= 0 || h <= 0 ||
        source.px.size() < static_cast<std::size_t>(source.w) * source.h)
    {
        return;
    }
    int x0 = x;
    int y0 = y;
    int x1 = x + w;
    int y1 = y + h;
    if (clipped(x0, y0, x1, y1))
    {
        return;
    }
    const float r = mask == Mask::Circle ? static_cast<float>(std::min(w, h)) / 2.0f
                                         : static_cast<float>(std::min(radius, std::min(w, h) / 2));
    for (int row = y0; row < y1; ++row)
    {
        const float sy = (static_cast<float>(row - y) + 0.5f) * static_cast<float>(source.h) / static_cast<float>(h) - 0.5f;
        const int iy = std::clamp(static_cast<int>(std::floor(sy)), 0, source.h - 1);
        const int iy2 = std::min(iy + 1, source.h - 1);
        const float fy = clamp01(sy - static_cast<float>(iy));
        for (int column = x0; column < x1; ++column)
        {
            float coverage = 1.0f;
            if (mask != Mask::None)
            {
                coverage = rbox_coverage(static_cast<float>(column - x) + 0.5f,
                                         static_cast<float>(row - y) + 0.5f, static_cast<float>(w),
                                         static_cast<float>(h), r);
                if (coverage <= 0.0f)
                {
                    continue;
                }
            }
            const float sx = (static_cast<float>(column - x) + 0.5f) * static_cast<float>(source.w) / static_cast<float>(w) - 0.5f;
            const int ix = std::clamp(static_cast<int>(std::floor(sx)), 0, source.w - 1);
            const int ix2 = std::min(ix + 1, source.w - 1);
            const float fx = clamp01(sx - static_cast<float>(ix));
            const auto at = [&](int px, int py) { return source.px[static_cast<std::size_t>(py) * source.w + px]; };
            const Col a = at(ix, iy);
            const Col b = at(ix2, iy);
            const Col c = at(ix, iy2);
            const Col d = at(ix2, iy2);
            const Col top = mix(a, b, static_cast<int>(fx * 255.0f));
            const Col bottom = mix(c, d, static_cast<int>(fx * 255.0f));
            blend(column, row, mix(top, bottom, static_cast<int>(fy * 255.0f)),
                  static_cast<int>(coverage * static_cast<float>(alpha) + 0.5f));
        }
    }
}

int Surface::text(int x, int y, std::string_view utf8, Font font, Col color, int alpha)
{
    const FontFace &f = face(font);
    int pen = 0;
    std::size_t index = 0;
    while (index < utf8.size())
    {
        const std::uint32_t codepoint = display_codepoint(next_codepoint(utf8, index));
        if (zero_width(codepoint) || codepoint == '\n' || codepoint == '\r')
        {
            continue;
        }
        const int gx = x + (pen >> 6);
        if (gx > clip_.x + clip_.w)
        {
            break;
        }
        const GlyphInfo *glyph = find_glyph(f, codepoint);
        const EmojiInfo *emoji = glyph == nullptr ? find_emoji(codepoint) : nullptr;
        if (emoji != nullptr)
        {
            const int size = emoji_size(f);
            const int top = y + f.ascent - size + f.descent / 2;
            for (int row = 0; row < size; ++row)
            {
                const int sy = row * kEmojiSize / size;
                for (int column = 0; column < size; ++column)
                {
                    const int sx = column * kEmojiSize / size;
                    const unsigned char *p = k_emoji_rgba + emoji->offset + (static_cast<std::size_t>(sy) * kEmojiSize + sx) * 4;
                    if (p[3] != 0)
                    {
                        const Col color = (static_cast<Col>(p[0]) << 16) | (static_cast<Col>(p[1]) << 8) | p[2];
                        blend(gx + f.size / 14 + column, top + row, color, p[3] * alpha / 255);
                    }
                }
            }
            pen += advance_of(f, codepoint);
            continue;
        }
        if (glyph == nullptr)
        {
            const int box = f.size * 6 / 10;
            const int top = y + f.ascent - box - f.size / 10;
            rrect_outline(gx + 2, top, box - 2, box, 3, 2, color, alpha / 2);
            pen += advance_of(f, codepoint);
            continue;
        }
        const unsigned char *bits = f.bits + glyph->offset;
        for (int row = 0; row < glyph->h; ++row)
        {
            const int py = y + glyph->y + row;
            if (py < clip_.y || py >= clip_.y + clip_.h)
            {
                continue;
            }
            for (int column = 0; column < glyph->w; ++column)
            {
                const unsigned n = static_cast<unsigned>(row * glyph->w + column);
                const unsigned value = (bits[n / 2] >> ((n & 1u) * 4)) & 0x0fu;
                if (value != 0)
                {
                    blend(gx + glyph->x + column, py, color, static_cast<int>(value * 17u) * alpha / 255);
                }
            }
        }
        pen += glyph->advance;
    }
    return (pen + 63) >> 6;
}

int Surface::text_center(int cx, int y, std::string_view utf8, Font font, Col color, int alpha)
{
    return text(cx - measure(utf8, font) / 2, y, utf8, font, color, alpha);
}

int Surface::text_right(int right, int y, std::string_view utf8, Font font, Col color, int alpha)
{
    return text(right - measure(utf8, font), y, utf8, font, color, alpha);
}

int measure(std::string_view utf8, Font font)
{
    const FontFace &f = face(font);
    int pen = 0;
    std::size_t index = 0;
    while (index < utf8.size())
    {
        pen += advance_of(f, next_codepoint(utf8, index));
    }
    return (pen + 63) >> 6;
}

std::string ellipsize(std::string_view utf8, Font font, int max_width)
{
    if (measure(utf8, font) <= max_width)
    {
        return std::string(utf8);
    }
    const FontFace &f = face(font);
    const int dots = advance_of(f, 0x2026);
    int pen = 0;
    std::size_t index = 0;
    std::size_t keep = 0;
    while (index < utf8.size())
    {
        const std::size_t start = index;
        pen += advance_of(f, next_codepoint(utf8, index));
        if (((pen + dots + 63) >> 6) > max_width)
        {
            keep = start;
            break;
        }
        keep = index;
    }
    std::string out(utf8.substr(0, keep));
    while (!out.empty() && out.back() == ' ')
    {
        out.pop_back();
    }
    out += "\xE2\x80\xA6";
    return out;
}

std::vector<std::string> wrap(std::string_view utf8, Font font, int max_width, std::size_t max_lines)
{
    std::vector<std::string> lines;
    const FontFace &f = face(font);
    std::string line;
    int line_width = 0;
    std::size_t index = 0;
    const auto push = [&](bool force) {
        if (!line.empty() || force)
        {
            while (!line.empty() && line.back() == ' ')
            {
                line.pop_back();
            }
            lines.push_back(line);
        }
        line.clear();
        line_width = 0;
    };
    while (index < utf8.size() && lines.size() < max_lines)
    {
        if (utf8[index] == '\n')
        {
            push(true);
            ++index;
            continue;
        }
        // Take the next word with its trailing spaces.
        std::size_t end = index;
        int word_width = 0;
        while (end < utf8.size() && utf8[end] != ' ' && utf8[end] != '\n')
        {
            word_width += advance_of(f, next_codepoint(utf8, end));
        }
        std::size_t spaces = end;
        int space_width = 0;
        while (spaces < utf8.size() && utf8[spaces] == ' ')
        {
            space_width += advance_of(f, ' ');
            ++spaces;
        }
        const std::string_view word = utf8.substr(index, end - index);
        if (((line_width + word_width + 63) >> 6) <= max_width)
        {
            line.append(word);
            line.append(spaces - end, ' ');
            line_width += word_width + space_width;
        }
        else if (((word_width + 63) >> 6) <= max_width)
        {
            push(false);
            if (lines.size() >= max_lines)
            {
                break;
            }
            line.append(word);
            line.append(spaces - end, ' ');
            line_width = word_width + space_width;
        }
        else
        {
            // A word longer than a line breaks anywhere.
            std::size_t at = index;
            while (at < end && lines.size() < max_lines)
            {
                const std::size_t start = at;
                const int width = advance_of(f, next_codepoint(utf8, at));
                if (((line_width + width + 63) >> 6) > max_width && !line.empty())
                {
                    push(false);
                }
                line.append(utf8.substr(start, at - start));
                line_width += width;
            }
            line.append(spaces - end, ' ');
            line_width += space_width;
        }
        index = spaces;
    }
    if (lines.size() < max_lines)
    {
        push(false);
    }
    else if (index < utf8.size() && !lines.empty())
    {
        lines.back() = ellipsize(lines.back() + "\xE2\x80\xA6", font, max_width);
    }
    if (lines.empty())
    {
        lines.emplace_back();
    }
    return lines;
}
} // namespace yap::gfx
