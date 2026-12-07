#pragma once

#include "yap_gfx.hpp"
#include "yap_ipc.hpp"
#include "yap_pad.hpp"

namespace yap::ui
{
struct Clock
{
    int offset_minutes = 0; // local time minus UTC
    bool h24 = true;
};

void init(Client &client, Clock clock);
// One frame: reads the controller edges, sends commands, draws the screen.
void frame(Client &client, const PadState &pad, gfx::Surface &surface, unsigned long long now_ms,
           long long unix_now);

// Sample data for the local preview mode and the PC preview tool.
void fill_demo(State &state, long long unix_now);

// For the PC preview tool: put the UI in a named situation.
void preview_scene(Client &client, const char *scene);
} // namespace yap::ui
