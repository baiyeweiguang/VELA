#include "vela.h"
#include <stdio.h>

static double add(double a, double b) { return a + b; }
static double sub(double a, double b) { return a - b; }

int main(int argc, char **argv) {
    if (argc != 2) {
        fprintf(stderr, "usage: add file.vela|file.vprog\n");
        return 2;
    }
    vela_engine e = vela_new();
    uint8_t status;
    if (!e || !vela_register_f64_2(e, "add", add) ||
        !vela_register_f64_2(e, "sub", sub) ||
        !vela_load(e, argv[1]) || !vela_script(e, &status)) {
        fprintf(stderr, "%s\n", vela_error());
        if (e) vela_close(e);
        return 1;
    }
    vela_span output = vela_output(e);
    if (fwrite(output.data, 1, output.len, stdout) != output.len) status = 1;
    vela_close(e);
    return status;
}
