#include "ops.h"

static void (*handler)(int);

static void cmd_list(void) {}
static void cmd_quit(void) {}
static void tick(void) {}
static int device_open_minor(int minor) { return minor; }

struct command {
	const char *name;
	void (*run)(void);
};

static const struct command commands[] = {
	{ "list", cmd_list },
	{ "quit", cmd_quit },
};

static int (*const syscalls[])(int) = {
	[0] = 0,
	[1] = device_open_minor,
};

int device_open(struct device *dev, int minor)
{
	dev->refs++;
	return dev->ops->open(minor);
}

void register_handler(void (*fn)(int))
{
	handler = fn;
}

void dispatch(int event)
{
	if (handler)
		handler(event);
}

static void on_event(int event)
{
	(void)event;
}

int main(void)
{
	struct device d = { "disk0", &disk_ops, 0 };
	register_handler(on_event);
	for (unsigned i = 0; i < sizeof(commands) / sizeof(commands[0]); i++)
		commands[i].run();
	TWICE(tick);
	dispatch(1);
	return device_open(&d, 0) + syscalls[1](0);
}
