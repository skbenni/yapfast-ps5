#pragma once

namespace yap
{
enum class MicStatus
{
    Unknown,
    Ready,       // a microphone opened
    Missing,     // the system refused one: none plugged in, or not allowed
    Unavailable, // the microphone library could not be loaded
};

// Opens and closes the microphone; code is the system's error when it fails.
MicStatus mic_check(unsigned &code);
} // namespace yap
