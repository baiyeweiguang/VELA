#include <pybind11/pybind11.h>

namespace velaaudio::extend {
void bind_fft(pybind11::module_& m);
void bind_graph(pybind11::module_& m);
}

PYBIND11_MODULE(_vela_nativeaudio, m) {
    velaaudio::extend::bind_fft(m);
    velaaudio::extend::bind_graph(m);
}
