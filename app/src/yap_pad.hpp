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
};

class Pad
{
  public:
    bool open();
    PadState poll();

  private:
    int handle_ = -1;
    PadState previous_;
    unsigned long long next_repeat_[4] = {0, 0, 0, 0};
};
} // namespace yap
