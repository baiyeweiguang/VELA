// The input and output rotations, window and overlap-add are shared with
// vela/audio/extend/mdct.py. Only the dense positive-sign DFT runs here.
#define POCKETFFT_NO_MULTITHREADING
#define POCKETFFT_NO_VECTORS
#include "pocketfft/pocketfft_hdronly.h"
#include <pybind11/complex.h>
#include <pybind11/pybind11.h>
#include <pybind11/stl.h>

namespace velaaudio::extend {

void bind_fft(pybind11::module_& m) {
    using Complex = std::complex<double>;
    m.def("inverse", [](std::vector<Complex> values) {
        if (!values.empty()) {
            pybind11::gil_scoped_release release;
            const pocketfft::stride_t stride{sizeof(Complex)};
            pocketfft::c2c({values.size()}, stride, stride, {0}, pocketfft::BACKWARD,
                           values.data(), values.data(), 1.0);
        }
        return values;
    });
}

} // namespace velaaudio::extend
