typedef void (*handler)(void);
static void receive(void) {}
static void discard(void) {}
struct ops { handler run; };
static const struct ops handlers[] = { {receive}, {discard}, {receive} };
static handler const table[] = { receive, discard, receive };
void repeat(void) {
    handlers[0].run();
    handlers[1].run();
    handlers[2].run();
}
void repeat_table(void) {
    table[0]();
    table[1]();
    table[2]();
}
void invoke(handler fn) {
    fn();
    fn();
}
void pass(void) {
    invoke(receive);
    invoke(discard);
    invoke(receive);
}
void aliases(void) {
    handler action = receive;
    action();
    action = discard;
    action();
    action = receive;
    action();
}
void mixed(void) {
    receive();
    table[0]();
}
void both(void) {
    table[2]();
    handlers[0].run();
}
