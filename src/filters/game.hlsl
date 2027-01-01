// One pass over sRGB BGRA or linear scRGB FP16. Each output pixel maps to
// one source texel, with clamped neighbourhood reads for local effects.
Texture2D<float4> source : register(t0);
Texture3D<float4> lookup : register(t1);
SamplerState linearClamp : register(s0);
cbuffer Settings : register(b0) {
    float brightness, contrast, saturation, warmth;
    float detail, vibrance, shadowLift, vignette;
    float bloom, grain, tint, letterbox;
    float colorAid, lutMix, hdrInput, hdrOutput;
    float4 domainMin, domainMax;
    float adaptiveColor, localContrast, toneCurve, highlightBoost;
    float paperWhite, peakWhite, neutral, reserved;
};

static const float3 rec709 = float3(0.2126, 0.7152, 0.0722);

float4 vs_main(uint id : SV_VertexID) : SV_POSITION {
    return float4(id == 1 ? 3 : -1, id == 2 ? -3 : 1, 0, 1);
}

float3 sampleAt(int2 p, int2 last) {
    return source.Load(int3(clamp(p, int2(0,0), last), 0)).rgb;
}

float maximum(float3 c) { return max(c.r, max(c.g, c.b)); }
float minimum(float3 c) { return min(c.r, min(c.g, c.b)); }

// Extend the transfer symmetrically for negative wide-gamut scRGB values.
float3 fromLinear(float3 linearRgb) {
    float3 x = abs(linearRgb);
    return sign(linearRgb) * lerp(12.92 * x, 1.055 * pow(x, 1.0 / 2.4) - 0.055, step(0.0031308, x));
}

float3 toLinear(float3 c) {
    float3 x = abs(c);
    return sign(c) * lerp(x / 12.92, pow((x + 0.055) / 1.055, 2.4), step(0.04045, x));
}

float3 gradeSpace(float3 raw, float white) {
    [branch] if (hdrInput > 0) return fromLinear(raw / white);
    return raw;
}

// A soft shoulder rolls native highlights into SDR. Below the knee (relative
// to paper white), leave scene values alone. Scale all channels together.
float3 toSdr(float3 linearRgb) {
    float3 c = linearRgb / paperWhite;
    float peak = maximum(c);
    if (peak > 0.70) {
        float shoulder = 1.0 - 0.09 / (peak - 0.40);
        c *= shoulder / peak;
    }
    return fromLinear(saturate(c));
}

// Cross and diagonal samples estimate relative brightness over two scales.
// Use the original frame so grading does not feed back into the estimate.
float neighbourhood(int2 p, int2 last, int radius, float white) {
    float3 average = sampleAt(p + int2(radius, 0), last) + sampleAt(p - int2(radius, 0), last)
                   + sampleAt(p + int2(0, radius), last) + sampleAt(p - int2(0, radius), last);
    int2 d = int2(radius * 2, radius * 2);
    average += sampleAt(p + d, last) + sampleAt(p - d, last);
    d.x = -d.x;
    average += sampleAt(p + d, last) + sampleAt(p - d, last);
    return saturate(dot(gradeSpace(average * 0.125, white), rec709));
}

// Increase the distance from neutral where headroom exists. Fade the effect
// near black, white, already saturated colours and warm skin-like hues.
float3 adaptColor(float3 c) {
    float y = dot(c, rec709);
    float hi = maximum(c), lo = minimum(c), span = hi - lo;
    float room = min((1.0 - hi) / max(hi - y, 0.0001), lo / max(y - lo, 0.0001));
    float skin = smoothstep(0.0, 0.09, c.r - c.g) * smoothstep(-0.02, 0.06, c.g - c.b);
    float gain = adaptiveColor * 4.0 * y * (1.0 - y) * (1.0 - 0.65 * skin);
    gain *= 1.0 - smoothstep(0.10, 0.85, span);
    return c + (c - y) * max(0.0, min(room, gain));
}

float3 adaptTone(float3 c, float localDelta) {
    float y = saturate(dot(c, rec709));
    float change = toneCurve * (2.0 * y - 1.0);
    // Reduce amplification at large discontinuities to avoid bright halos.
    change += localContrast * 4.0 * localDelta / (1.0 + 80.0 * localDelta * localDelta);
    float shift = y * (1.0 - y) * change;
    return shift > 0 ? c + (1.0 - c) * (shift / max(1.0 - y, 0.0001))
                     : c + c * (shift / max(y, 0.0001));
}

float4 grade(float4 position : SV_POSITION) : SV_TARGET {
    uint width, height;
    source.GetDimensions(width, height);
    int2 p = int2(position.xy);
    int2 last = int2(width, height) - 1;
    float3 raw = source.Load(int3(p, 0)).rgb;
    [branch] if (neutral > 0 && hdrInput == hdrOutput) return float4(raw, 1);
    // Grade an HDR pixel in a bounded working range, then restore its
    // original linear exposure. A colour LUT must not clip every highlight.
    float white = hdrInput > 0 ? max(paperWhite, maximum(raw)) : 1.0;
    float3 c = gradeSpace(raw, white);
    float sourceLuma = saturate(dot(c, rec709));
    float localDelta = 0;
    [branch] if (localContrast > 0 || (hdrOutput > 0 && hdrInput == 0 && highlightBoost > 0)) {
        int radius = clamp(int(width / 200), 2, 16);
        localDelta = sourceLuma - neighbourhood(p, last, radius, white);
    }
    [branch] if (bloom > 0) {
        float3 glow = 0;
        // Keep all 25 HDR taps in linear light. 0.367 is the linear-light
        // equivalent of the SDR bloom threshold.
        float threshold = hdrInput > 0 ? 0.367 : 0.64;
        [unroll] for (int y = -2; y <= 2; ++y) {
            [unroll] for (int x = -2; x <= 2; ++x) {
                float3 s = sampleAt(p + int2(x, y) * 3, last) / white;
                glow += max(s - threshold, 0) / (1.0 + x*x + y*y);
            }
        }
        c += glow * (0.22 * bloom);
    }
    [branch] if (detail > 0) {
        float3 blur = (sampleAt(p + int2(-1,0), last) + sampleAt(p + int2(1,0), last)
                     + sampleAt(p + int2(0,-1), last) + sampleAt(p + int2(0,1), last)) * 0.25;
        c += clamp(c - gradeSpace(blur, white), -0.12, 0.12) * detail;
    }
    c = (c - 0.5) * (1.0 + contrast) + 0.5 + brightness;
    c += float3(1, 0.1, -1) * warmth;
    c += float3(1, -1, 1) * tint;
    float luma = saturate(dot(c, float3(0.2126, 0.7152, 0.0722)));
    float chroma = saturate(max(c.r,max(c.b,c.g)) - min(c.r,min(c.b,c.g)));
    c = lerp(luma.xxx, c, (1.0 + saturation) * (1.0 + vibrance * (1.0 - chroma)));
    c += shadowLift * (1 - luma) * (1 - luma);
    if (toneCurve != 0 || localContrast > 0) c = adaptTone(c, localDelta);
    if (adaptiveColor > 0) c = adaptColor(c);
    if (lutMix > 0) {
        uint w, h, d;
        lookup.GetDimensions(w, h, d);
        float3 uvw = saturate((c - domainMin.xyz) / (domainMax.xyz - domainMin.xyz));
        uvw = (uvw * (float(w) - 1) + 0.5) / float(w);
        c = lerp(c, lookup.SampleLevel(linearClamp, uvw, 0).rgb, lutMix);
    }
    // Shift low-contrast channel differences into the remaining channels.
    if (colorAid == 1) c.gb += (c.r - c.g) * float2(0.25, 0.65);
    if (colorAid == 2) c.rb += (c.g - c.r) * float2(0.25, 0.65);
    if (colorAid == 3) c.rg += (c.b - c.g) * float2(0.60, 0.20);
    if (grain > 0) {
        float noise = frac(52.982 * frac(dot(position.xy, float2(0.06711, 0.005837))));
        c += (noise - 0.5) * grain;
    }
    float2 pos = 2 * position.xy / float2(width,height) - 1;
    c *= 1 - vignette * smoothstep(0.16, 2.0, dot(pos,pos));
    if (abs(pos.y) > 1 - 2 * letterbox) c = 0;
    [branch] if (hdrInput > 0) {
        float3 scene = neutral > 0 ? raw : toLinear(clamp(c, -1.0, 1.0)) * white;
        [branch] if (hdrOutput > 0) return float4(scene, 1);
        return float4(toSdr(scene), 1);
    }
    [branch] if (hdrOutput > 0) {
        // Keep diffuse white close to the chosen paper white. Reserve peak
        // output for bright, isolated highlights against darker surroundings.
        float specular = smoothstep(0.72, 1.0, sourceLuma) * smoothstep(0.06, 0.60, localDelta);
        float light = lerp(paperWhite, peakWhite, specular * highlightBoost);
        return float4(toLinear(saturate(c)) * light, 1);
    }
    return float4(saturate(c), 1);
}
