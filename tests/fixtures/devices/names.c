const char *const event_names[] = {
#define EVENT(name, fn) #name,
#include "events.def"
#undef EVENT
};
