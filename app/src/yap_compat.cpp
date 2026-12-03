extern "C" void __assert(const char *, const char *, int) noexcept
{
    __builtin_trap();
}
