# VELA · Spectral audio

Import `mdct` from `"std:audio"` for grouped spectra. It snapshots the spectra immediately and caches the inverse transform on first use. Reuse the returned mono function with `!sound` or call it with local seconds.

```vela
!vela 0.6;
import {mdct} from "std:audio";
const data=[[16000,512,9],[1,-16,[[0,[27,9]],[-6,[27,-9]]]]];
const tone=mdct(data);
svg "0 0 80 40" {
  circle 40 20 8 fill=#168197;
  !sound 96ms $tone;
}
```

- Data is `[[rate,H,Q],...groups]`. Source rate in Hz, hop H in samples, and quantization limit Q are positive integers.
- A group is `[startFrame,gainDb,frames]` with optional fourth field `bands`. Frame i is centered at `(startFrame+i)*H/rate` seconds. The window spans one hop each side.
- A frame is `[offsetDb,...runs]`. Run `[k,...q]` gives consecutive signed integer coefficients from bin k, each with `|q|≤Q`. Keep runs nonoverlapping within bins 0 through H−1. Bin k is centered at `(k+.5)*rate/(2*H)` Hz.
- The coefficient for `q` is `10**((gainDb+offsetDb)/20)*q*Math.abs(q)/(Q*Q)`. Use `[0]` for a frame with no main spectrum.
- Each noise band `[lo,hi,...points]` fills zero bins in [lo,hi) between its first and last group-relative `[frame,dB]` points. Include at least one point, with strictly increasing frames. Band gain is relative to `gainDb` alone. Keep bands disjoint, gains finite and indices nonnegative safe integers.
