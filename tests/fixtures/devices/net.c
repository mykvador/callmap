#include "ops.h"

static int helper(void)
{
	return 2;
}

static int net_open(int minor)
{
	return helper() - minor;
}

static void net_close(int minor)
{
	(void)minor;
}

const struct ops net_ops = { net_open, net_close };
