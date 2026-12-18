#include "ops.h"

static int helper(void)
{
	return 1;
}

static int disk_open(int minor)
{
	return minor + helper();
}

static void disk_close(int minor)
{
	(void)minor;
}

const struct ops disk_ops = {
	.open = disk_open,
	.close = disk_close,
};
