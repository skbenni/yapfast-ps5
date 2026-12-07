#pragma once

#include <cstdint>

namespace yap
{
struct PadState
{
    bool cross = false;
    bool circle = false;
    bool square = false;
    bool triangle = false;
    bool up = false;
    bool down = false;
    bool left = false;
    bool right = false;
    bool options = false;
    bool l1 = false;
    bool r1 = false;
    bool l2 = false;
    bool r2 = false;
    bool l3 = false;
    bool r3 = false;
    bool touchpad = false;
    // Right stick: -1 scrolls up, +1 down, repeating while held.
    int scroll = 0;
};

class Pad
{
  public:
    bool open();
    PadState poll();

  private:
    int handle_ = -1;
    PadState previous_;
    unsigned long long next_repeat_[6] = {0, 0, 0, 0, 0, 0};
};
} // namespace yap
