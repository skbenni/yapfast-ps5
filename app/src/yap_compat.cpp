struct NotificationRequest
{
    unsigned char reserved[45];
    char message[3075];
};

extern "C" int sceKernelSendNotificationRequest(unsigned int, void *, unsigned long, int);

extern "C" void __assert(const char *, const char *, int) noexcept
{
    __builtin_trap();
}

extern "C" void yapfast_notify(const char *message) noexcept
{
    NotificationRequest request{};
    unsigned long index = 0;
    while (message[index] != '\0' && index < sizeof(request.message) - 1)
    {
        request.message[index] = message[index];
        ++index;
    }
    (void)sceKernelSendNotificationRequest(0, &request, sizeof(request), 0);
}
