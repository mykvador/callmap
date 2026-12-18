#ifndef OPS_H
#define OPS_H

struct ops {
	int (*open)(int minor);
	void (*close)(int minor);
};

struct device {
	const char *name;
	const struct ops *ops;
	int refs;
};

extern const struct ops disk_ops;
extern const struct ops net_ops;

int device_open(struct device *dev, int minor);
void register_handler(void (*fn)(int));
void dispatch(int event);

#define TWICE(f) do { f(); f(); } while (0)

#endif
