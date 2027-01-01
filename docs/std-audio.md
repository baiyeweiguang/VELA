# `std:audio` · Audio synthesis

**English** · [简体中文](std-audio_CN.md)

[Waveform parameters and state](#waveform-parameters-and-state) · [Sources and units](#sources-and-units) · [Envelopes and composition](#envelopes-and-composition) · [Filters and effects](#filters-and-effects) · [MDCT waveforms](#mdct-waveforms)

Construct and process waveforms with `std:audio`. Adapt a waveform to PCM before scheduling it with [`sound!`](spec.md#10-sound-events). See [Media export](usage.md#media-export).

The three circles below expand and sound in sequence. Horizontal position controls stereo panning. Each note uses the same start time for sound and motion. The visual reads scene seconds from `time`. The waveform receives seconds since its own start.

```vela
vela! 0.9;
import {sample,sine,fade,gain,pan} from "std:audio";
duration! 800ms;
svg! "0 0 160 40" {
  for(const [at,x,f] of [[0,20,440hz],[.3,80,554hz],[.6,140,660hz]]){
    const r=keyframes(time-at,[[0,5],[.02,14],[.2,5]]);
    circle! $x 20 $r fill=#168197;
    const note=fade(gain(sine(f),-16db),.2);
    const stereo=pan(note,x/80-1);
    sound! $(sample(Array.from({length:Math.round(.2*sampleRate)},(_,n)=>stereo(n/sampleRate,n)))) begin=$at;
  }
}
```

## PCM sources

The [beacon component](../examples/beacon/parts.vela) indexes source frames with `start+i`. Reading the second half first preserves the phase and decay of the pulse. `sound! $ping begin=$at;` shares the ring’s start time. Follow the [export steps](usage.md#twin-beacons) to check synchronization.

`sound! $source;` accepts a positive integer `sampleRate`, one or two `channels`, a positive integer frame count `frames` and a method `read(start,count)`. The reader must support arbitrary order and return exactly `count*channels` finite Float32 values for source frames `[start,start+count)`. Stereo alternates left and right. Any module can use `float32(array)` to create the immutable buffer.

`read(path)` and `sample(...)` implement this protocol. Different sample rates use linear interpolation at source frame positions.

```vela
vela! 0.9;
import {float32} from "std:audio";
function read(start,count) {
    const out=[];
    for(let i=0;i<count;i++) out.push(start+i===0?.25:0);
    return float32(out);
}
const source={sampleRate:48000,channels:1,frames:4800,read:read};
svg! { sound! $source begin=500ms; }
```

## Recorded voice

`read(path)` from `std:audio` loads an existing WAV recording as a callable `sample` waveform. Relative file access follows the [project image rules](std-image.md). Generate speech or record the line separately.

```text
vela! 0.9;
import {read} from "std:audio";
const line=read("./voice.wav");
svg! { sound! $line begin=1s; }
```

Use mono or stereo RIFF/WAVE with PCM 8, 16, 24 or 32 bits or finite IEEE float32. The compiler decodes to float32, interpolates linearly at the output rate and returns silence outside the source. Both `sample` and `read` expose `.sampleRate`, `.channels`, `.frames` and `.duration` (seconds). Each recording must fit the export byte and audio frame limits. A changed recording invalidates dependent samples. The manifest lists file hashes and dimensions under `audio_files`.

## Waveform parameters and state

In the tables, `w` denotes a [waveform function](spec.md#102-waveform-sampling), either a handwritten callback or a library waveform. Apart from `noise`, all functions below return waveform functions. Construction captures parameters and input data. Handwritten callbacks evaluate during sampling. All time parameters use seconds and frequencies use Hz. In expressions, `250ms` equals `0.25` and `2s` equals `2`. Numbers must be finite. Equals signs indicate default values.

**Dynamic parameters** Oscillator frequency `freq`, duty cycle `duty`, gain `value`, pan `p`, filter frequency `f` and quality factor `q` accept either numbers or mono functions `(s,n)=>number`. Constants are checked at construction and callback results at each frame. For example, `sine(s=>440+8*Math.sin(32*s))` produces vibrato. `lowpass(saw(110),envelope([[0,3000],[.2,500]]))` progressively filters out high frequencies over 0.2 seconds.

**State and channels** Each `sound!` event starts the library oscillators, filters and delay lines from their initial state. Repeated references to one library waveform within a composition, as in `stereo(w,w)`, evaluate that waveform once per frame. Handwritten callbacks can update captured state across samples of the [same event](spec.md#102-waveform-sampling). Later events start from the values at their own declaration. Using the same handwritten callback as two inputs calls it twice per frame. Processors preserve the input channel count unless specified otherwise. Fades, delay and reverb never extend an event. Allow enough duration in `sound!` to retain the tail.

**Direct sampling** Fixed-frequency oscillators, `envelope`, `sample` and similar sources accept direct reads at local times. For example, `sine(1)(.25)` returns 1. Dynamic-frequency oscillators, pink noise, filters, delays, reverb and waveforms containing these processors depend on earlier samples. For direct calls, start at `n=0` and pass `s=n/sampleRate` in order. The second argument `n` is optional. Starting again at 0 restarts sampling. Direct reads inside and outside events keep separate state.

## Sources and units

Use [`440hz`, `.5amp` or `-6db`](spec.md#41-primitive-values) for frequency and gain. `0db` leaves the amplitude unchanged and `-6db` roughly halves it. MIDI note `m` has frequency `440hz*2**((m-69)/12)`. MDCT decibel fields take plain numbers such as `-6`.

| Function | Result |
| --- | --- |
| `sine(freq)`, `saw(freq)`, `square(freq,duty=.5)`, `triangle(freq)` | Mono sine, sawtooth, pulse and triangle waves. Phase starts at 0 cycles. At fixed frequency it equals `s*freq`. A frequency function advances it by `freq/sampleRate` each frame. Require `0≤freq≤sampleRate/2` and `0<duty<1`. PolyBLEP smooths sawtooth and pulse discontinuities. PolyBLAMP smooths triangle corners. |
| `noise(n,seed=0)` | One deterministic noise value in [−1,1). `n` and `seed` are integers from 0 to 9007199254740991. Take value `n+1` of the seeded SplitMix64 sequence, multiply by 2 and subtract 1. Independent of `Math.random()` and `seed!`. |
| `white(seed=0)`, `pink(seed=0)` | Mono white or pink noise with the same seed range as `noise`. White sample `n` equals `noise(n,seed)`. Pink noise sums noise sources updated at different rates. |
| `sample(data,rate=sampleRate,channels=1)` | Copies nonempty PCM. Pass mono numbers or stereo `[left,right]` pairs. Only floating-point typed arrays accept `channels` (1 for mono, 2 for complete interleaved L,R pairs). Use a positive safe integer rate. Read frames directly at equal rates, otherwise interpolate linearly at `s*rate`. Out-of-range samples are 0. |
| `mdct(data)` | Decodes grouped spectra. See [MDCT waveforms](#mdct-waveforms). |

## Envelopes and composition

| Function | Result |
| --- | --- |
| `fade(w,d,a=.005,r=.02)` | Linear fade in over `a` seconds and fade out over `r` seconds within duration `d>0`. Overlap uses the smaller gain. Both fade times are nonnegative and 0 skips the respective fade. Silence outside the interval. |
| `envelope(points)` | Mono envelope linearly interpolated from a nonempty list of `[[seconds,value],...]` points copied at construction. Times are nonnegative and strictly increasing. Holds the nearest endpoint outside the interval. |
| `gain(w,value)` | Multiplies each channel by linear amplitude ratio `value`. |
| `mix(...waves)` | Adds one or more waveforms per channel in argument order without normalization. If any waveform is stereo, mono values feed both channels. |
| `pan(w,p)` | Distributes a mono waveform between channels with equal-power gains `sqrt((1-p)/2)` and `sqrt((1+p)/2)`. −1 is hard left, 0 center and 1 hard right. |
| `stereo(left,right)` | Two mono waveforms as the left and right channels |

## Filters and effects

| Function | Processing |
| --- | --- |
| `lowpass(w,f,q=.707)`, `highpass(w,f,q=.707)`, `bandpass(w,f,q=1)`, `notch(w,f,q=1)` | Low-pass, high-pass, band-pass and notch filters. A second-order state-variable filter processes each channel separately. Require `0<f<sampleRate/2` and `0.001≤q≤1000`. |
| `delay(w,time,feedback=0,mix=.5)` | Delay of `0<time≤10` seconds rounded to the nearest sample, with at least one sample. Feedback lies in (−1,1). Wet fraction `mix` ranges from 0 for dry only to 1 for delayed only. |
| `reverb(w,decay=1.5,mix=.25)` | Four parallel feedback delay lines generate reverb. The time for a 60 dB decay satisfies `0<decay≤60`. `mix` works as in `delay`. |

## MDCT waveforms

`mdct(data)` from `std:audio` validates and captures spectral data at call time and returns a reusable mono waveform function. Later input array mutations have no effect. The first in-range read performs the inverse transform and caches the result. Visual code can also read the waveform directly. `sound!` sets the track, start and duration.

```vela
vela! 0.9;
import {mdct,sample} from "std:audio";
const frames=[-9,0,-12].map(d=>[d,[27,9,-9]]);
const bands=[[92,104,[0,-24],[2,-48]]];
const voiceData=[
  [16000,512,9],
  [1,-12,frames,bands],
  [6,-18,frames]
];
const voice=mdct(voiceData);
svg! { sound! $(sample(Array.from({length:Math.round(.288*sampleRate)},(_,n)=>voice(n/sampleRate,n)))) begin=1s; }
```

### Spectral data

`data` is an array `[[rate,hop,quant],...groups]`. The first item holds three positive integers giving the source sample rate in Hz, the number of source samples between adjacent frame centers and the maximum absolute quantized coefficient. Frames below are spectral frames numbered from 0. With `H=hop`, frame `m` is centered `m*H/rate` seconds after the event starts. The window spans `2*H` source samples.

| Item | Array | Meaning |
| --- | --- | --- |
| Group | `[start,gainDb,frames,bands]` | Starts at frame `start` within the event and shares base gain `gainDb`. The data determines the group length. Optional `bands` defaults to `[]`. |
| Frame | `[gainOffsetDb,...runs]` | `frames[i]` represents frame `start+i`. The gain offset applies only to this frame's main spectrum. `[0]` occupies one frame with a zero main spectrum. |
| Run of bins | `[k,...q]` | Writes one or more signed integers in `[-quant,quant]` starting at bin `k`. Unwritten bins are zero. |
| Noise band | `[lo,hi,...points]` | Fills bins in `[lo,hi)` with noise wherever the main spectral coefficient is zero. |
| Control point | `[i,db]` | Frame index relative to the group start and decibels relative to the group's base gain. Each band needs at least one point, with strictly increasing frame indices. |

In the example, frames are 32 ms apart. `[27,9,-9]` sets bins 27 and 28 to 9 and −9 respectively. Both groups reuse the same three frames. The second starts 160 ms later, attenuates the main spectrum by 6 dB and omits noise bands.

`groups`, `frames` and `bands` are lists of groups, frames and noise bands respectively. Each can be empty. Frame and bin indices are nonnegative integers. Each frame has `H` bins. Runs within one frame must stay in bounds and cannot overlap. Bands satisfy `0≤lo<hi≤H` and cannot overlap within a group.

All decibel values, sums of group gain and offsets in decibels, converted gains and accumulated coefficients for any frame and bin must be finite. Integer magnitudes cannot exceed 9007199254740991, including absolute frame indices `start+i` and noise indices `m*H+k`. Invalid structure, type or range raises `E_TYPE`. The array length budget limits window length.

### Decoding

**Coefficients** Bin `k` has center frequency `(k+0.5)*rate/(2*H)` Hz. Let `G(d)=10**(d/20)`. A quantized value `q` gives the following main spectral coefficient.

```text
G(gainDb + gainOffsetDb) × q × |q| / quant²
```

**Noise** Each band interpolates decibels linearly by frame index between the first and last control points, with no fill outside that interval. A band may extend past the end of `frames`. Missing frames act as `[0]`. Let `d` be the interpolated value. For each bin to fill in the band, take `noise(m*H+k,42)`. Scale the resulting values uniformly so their Euclidean norm equals `G(gainDb+d)`. An all-zero set stays zero.

**Synthesis** Compute the main spectrum and noise independently for each group. Sum all groups' coefficients by absolute frame `m` and bin `k` to obtain `a[m,k]`, then perform an inverse transform for that frame. Add the following value to source sample `(m−1)H+r` for `0≤r<2H`, discarding negative indices. Windows extend across group boundaries.

```text
w(r) = sin(π(r+0.5)/(2H))
x(r) = w(r) × Σₖ a[m,k] cos(π(r+0.5+H/2)(k+0.5)/H)
```

The returned function reads only its first argument `s`, a finite local time in seconds. Negative times return 0. Other times map to source position `s*rate`. Fractional positions interpolate linearly between adjacent samples. Samples with no contribution are zero. `sound!` still samples at `sampleRate` and discards everything beyond the event duration.
