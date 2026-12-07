#pragma once

// Software renderer for the Yapfast UI: draws into a linear 1920x1080 frame
// with antialiased shapes, alpha blending and proportional UTF-8 text. The
// boilerplate's Canvas only presents the finished frame.

#include <cstdint>
#include <memory>
#include <string>
#include <string_view>
#include <vector>

namespace yap::gfx
{
constexpr int kWidth = 1920;
constexpr int kHeight = 1080;

// Colors are written 0xRRGGBB.
using Col = std::uint32_t;

struct GlyphInfo
{
    std::uint32_t codepoint;
    std::int32_t advance; // 26.6 fixed point
    std::int16_t x;
    std::int16_t y;
    std::uint16_t w;
    std::uint16_t h;
    std::uint32_t offset;
};

struct FontFace
{
    int size;
    int ascent;
    int descent;
    unsigned count;
    const GlyphInfo *glyphs;
    const unsigned char *bits;
};

enum class Font
{
    Small,
    Body,
    BodyBold,
    Title,
    Heading,
    Display
};

const FontFace &face(Font font);
int line_height(Font font);

// An RGB picture, 0xRRGGBB per pixel.
struct Image
{
    int w = 0;
    int h = 0;
    std::vector<std::uint32_t> px;
};
using ImageRef = std::shared_ptr<const Image>;

enum class Mask
{
    None,
    Circle,
    Rounded
};

struct Rect
{
    int x = 0;
    int y = 0;
    int w = 0;
    int h = 0;
};

class Surface
{
  public:
    Surface();

    std::uint32_t *pixels() { return px_.data(); }
    const std::uint32_t *pixels() const { return px_.data(); }

    void push_clip(Rect rect);
    void pop_clip();

    void clear(Col color);
    void fill(int x, int y, int w, int h, Col color, int alpha = 255);
    void vgradient(int x, int y, int w, int h, Col top, Col bottom, int alpha = 255);
    void hgradient(int x, int y, int w, int h, Col left, Col right, int alpha = 255);
    void rrect(int x, int y, int w, int h, int radius, Col color, int alpha = 255);
    void rrect_outline(int x, int y, int w, int h, int radius, int thickness, Col color,
                       int alpha = 255);
    void shadow(int x, int y, int w, int h, int radius, int blur, int alpha);
    void circle(float cx, float cy, float r, Col color, int alpha = 255);
    void ring(float cx, float cy, float r, float thickness, Col color, int alpha = 255);
    void line(float x0, float y0, float x1, float y1, float thickness, Col color, int alpha = 255);
    void image(const Image &image, int x, int y, int w, int h, Mask mask, int radius = 0,
               int alpha = 255);

    // Draws text with its top at y; returns the width drawn.
    int text(int x, int y, std::string_view utf8, Font font, Col color, int alpha = 255);
    // Text horizontally centered on cx.
    int text_center(int cx, int y, std::string_view utf8, Font font, Col color, int alpha = 255);
    // Text right-aligned to right.
    int text_right(int right, int y, std::string_view utf8, Font font, Col color, int alpha = 255);

  private:
    void blend(int x, int y, Col color, int alpha);
    bool clipped(int &x0, int &y0, int &x1, int &y1) const;

    std::vector<std::uint32_t> px_;
    std::vector<Rect> clips_;
    Rect clip_;
};

int measure(std::string_view utf8, Font font);
std::string ellipsize(std::string_view utf8, Font font, int max_width);
std::vector<std::string> wrap(std::string_view utf8, Font font, int max_width, std::size_t max_lines);

// Decodes one UTF-8 sequence at index, advancing index; invalid bytes map to U+FFFD.
std::uint32_t next_codepoint(std::string_view utf8, std::size_t &index);

Col mix(Col a, Col b, int t); // t = 0..255, 0 gives a
} // namespace yap::gfx
