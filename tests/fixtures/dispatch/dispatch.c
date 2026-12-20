extern int puts(const char *);

typedef void (*action)(void);

struct ops {
    action fire;
};

static void tick(void) { puts("tick"); }
static void stop(void) { puts("stop"); }
static void wake(void) { puts("wake"); }

static void direct(void) { tick(); }
static void nested(void) { direct(); }
static void sequential(void) { stop(); wake(); }
static void invoke(action fn) { fn(); }
static void first(void) { invoke(tick); }
static void second(void) { invoke(stop); }
static void forward(action fn) { invoke(fn); }
static void forwarded(void) { forward(wake); }

static void copy(action fn)
{
    action local = fn;
    local();
}

static void copied(void) { copy(stop); }
static void stored(void)
{
    action fn = tick;
    (void)fn;
}

static const struct ops disk_ops = { tick };
static const struct ops net_ops = { stop };
static void disk(void) { disk_ops.fire(); }
static void net(void) { net_ops.fire(); }
static void start(const struct ops *ops) { ops->fire(); }
static void disk_start(void) { start(&disk_ops); }
static void net_start(void) { start(&net_ops); }

static action const events[] = { tick, stop, wake };
static void event_zero(void) { events[0](); }
static void event_two(void) { events[2](); }

static void replace(action fn)
{
    fn = wake;
    fn();
}

static void replaced(void) { replace(tick); }

#define RUN(entry) do { puts(#entry); entry(); } while (0)

int main(void)
{
    RUN(direct);
    RUN(nested);
    RUN(sequential);
    RUN(first);
    RUN(second);
    RUN(forwarded);
    RUN(copied);
    RUN(stored);
    RUN(disk);
    RUN(net);
    RUN(disk_start);
    RUN(net_start);
    RUN(event_zero);
    RUN(event_two);
    RUN(replaced);
    return 0;
}
