#include "yap_pad.hpp"

#include <chrono>
#include <cstring>

extern "C"
{
    int scePadInit();
    int scePadOpen(int user_id, int type, int index, const void *param);
    int scePadReadState(int handle, void *data);
    int sceUserServiceInitialize(const void *param);
    int sceUserServiceGetInitialUser(int *user_id);
}

namespace yap
{
namespace
{
struct PadData
{
    std::uint32_t buttons;
    std::uint8_t left_x;
    std::uint8_t left_y;
    std::uint8_t right_x;
    std::uint8_t right_y;
    std::uint8_t l2;
    std::uint8_t r2;
    std::uint8_t padding[2];
    std::uint8_t rest[240];
};

constexpr std::uint8_t kStickLow = 64;
constexpr std::uint8_t kStickHigh = 192;

unsigned long long now_ms()
{
    using namespace std::chrono;
    return duration_cast<milliseconds>(steady_clock::now().time_since_epoch()).count();
}

constexpr std::uint32_t kCross = 0x4000;
constexpr std::uint32_t kCircle = 0x2000;
constexpr std::uint32_t kSquare = 0x8000;
constexpr std::uint32_t kTriangle = 0x1000;
constexpr std::uint32_t kUp = 0x0010;
constexpr std::uint32_t kRight = 0x0020;
constexpr std::uint32_t kDown = 0x0040;
constexpr std::uint32_t kLeft = 0x0080;
constexpr std::uint32_t kL1 = 0x0400;
constexpr std::uint32_t kR1 = 0x0800;
constexpr std::uint32_t kOptions = 0x0008;
} // namespace

bool Pad::open()
{
    sceUserServiceInitialize(nullptr);
    int user = -1;
    if (sceUserServiceGetInitialUser(&user) < 0 || user < 0)
    {
        return false;
    }
    if (scePadInit() < 0)
    {
        return false;
    }
    handle_ = scePadOpen(user, 0, 0, nullptr);
    return handle_ >= 0;
}

PadState Pad::poll()
{
    PadState current;
    if (handle_ < 0)
    {
        return current;
    }
    PadData data{};
    if (scePadReadState(handle_, &data) < 0)
    {
        return current;
    }
    const std::uint32_t bits = data.buttons;
    current.cross = (bits & kCross) != 0;
    current.circle = (bits & kCircle) != 0;
    current.square = (bits & kSquare) != 0;
    current.triangle = (bits & kTriangle) != 0;
    current.up = (bits & kUp) != 0 || data.left_y < kStickLow || data.right_y < kStickLow;
    current.down = (bits & kDown) != 0 || data.left_y > kStickHigh || data.right_y > kStickHigh;
    current.left = (bits & kLeft) != 0 || data.left_x < kStickLow || data.right_x < kStickLow;
    current.right = (bits & kRight) != 0 || data.left_x > kStickHigh || data.right_x > kStickHigh;
    current.l1 = (bits & kL1) != 0;
    current.r1 = (bits & kR1) != 0;
    current.options = (bits & kOptions) != 0;

    PadState edges;
    edges.cross = current.cross && !previous_.cross;
    edges.circle = current.circle && !previous_.circle;
    edges.square = current.square && !previous_.square;
    edges.triangle = current.triangle && !previous_.triangle;
    edges.options = current.options && !previous_.options;
    edges.l1 = current.l1 && !previous_.l1;
    edges.r1 = current.r1 && !previous_.r1;

    const bool held[4] = {current.up, current.right, current.down, current.left};
    bool *const out[4] = {&edges.up, &edges.right, &edges.down, &edges.left};
    const unsigned long long now = now_ms();
    for (int index = 0; index < 4; ++index)
    {
        if (!held[index])
        {
            next_repeat_[index] = 0;
            *out[index] = false;
            continue;
        }
        if (next_repeat_[index] == 0)
        {
            *out[index] = true;
            next_repeat_[index] = now + 350;
        }
        else if (now >= next_repeat_[index])
        {
            *out[index] = true;
            next_repeat_[index] = now + 120;
        }
        else
        {
            *out[index] = false;
        }
    }

    previous_ = current;
    return edges;
}
} // namespace yap
