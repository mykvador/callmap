static void on_boot(void) {}
static void on_halt(void) {}

void (*const event_handlers[])(void) = {
#define EVENT(name, fn) fn,
#include "events.def"
#undef EVENT
};

void fire(int event)
{
	event_handlers[event]();
}
