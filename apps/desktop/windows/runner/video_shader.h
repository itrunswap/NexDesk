#ifndef RUNNER_VIDEO_SHADER_H_
#define RUNNER_VIDEO_SHADER_H_

namespace nexdesk {

// Single draw: scale sampler coordinates, interpret the decoder's SDR layout,
// and apply a bounded cross-shaped contrast-adaptive sharpen. The five-tap
// weight follows the FidelityFX CAS formulation (AMD GPUOpen).
inline constexpr char kVideoShader[] = R"hlsl(
  Texture2D primary : register(t0);
  Texture2D chroma : register(t1);
  Texture2D chromaV : register(t2);
  Texture2DArray nv12Luma : register(t3);
  Texture2DArray nv12Chroma : register(t4);
  SamplerState linearClamp : register(s0);
  cbuffer Video : register(b0) {
    float2 sourceSize;
    float sharpness;
    uint layout;
    uint scale;
    uint colorSpace;
    uint2 padding;
    float4 nativeRect;
  };

  struct Vertex {
    float4 position : SV_Position;
    float2 uv : TEXCOORD;
  };

  Vertex VS(uint index : SV_VertexID) {
    Vertex vertex;
    vertex.uv = float2((index << 1) & 2, index & 2);
    vertex.position = float4(vertex.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return vertex;
  }

  float3 sampleVideo(float2 uv) {
    float y;
    float2 cbcr;
    if (layout == 5) {
      // The MFT may align its allocation beyond the visible picture. Clamp
      // the filter at the visible edges before mapping into the coded slice.
      float2 edge = 0.5 / sourceSize;
      float2 yuv = clamp(uv, edge, 1 - edge);
      float2 cuv = clamp(uv, 2 * edge, 1 - 2 * edge);
      y = nv12Luma.SampleLevel(linearClamp, float3(nativeRect.xy + yuv * nativeRect.zw, 0), 0).r;
      cbcr = nv12Chroma.SampleLevel(linearClamp, float3(nativeRect.xy + cuv * nativeRect.zw, 0), 0).rg;
    } else {
      if (layout == 0) return primary.SampleLevel(linearClamp, uv, 0).rgb;
      float2 edge = 0.5 / sourceSize;
      float2 puv = nativeRect.xy + clamp(uv, edge, 1 - edge) * nativeRect.zw;
      y = primary.SampleLevel(linearClamp, puv, 0).r;
      cbcr = chroma.SampleLevel(linearClamp, puv, 0).rg;
      if (layout != 1) cbcr.y = chromaV.SampleLevel(linearClamp, puv, 0).r;
    }
    if (colorSpace == 1) {
      float2 c = cbcr - (128.0 / 255.0);
      return saturate(y + float3(1.5748 * c.y, -0.187324 * c.x - 0.468124 * c.y, 1.8556 * c.x));
    }
    // BT.601 studio range for WebRTC and older Native UDP peers.
    float l = (y * 255 - 16) / 219;
    float2 c = (cbcr * 255 - 128) / 224;
    return saturate(l + float3(1.402 * c.y, -0.344136 * c.x - 0.714136 * c.y, 1.772 * c.x));
  }

  // Catmull-Rom reconstruction. Fold the central two positively weighted
  // samples into a bilinear lookup on each axis, reducing sixteen taps to nine.
  void cubicWeights(float t, out float3 w, out float middle) {
    float t2 = t * t, t3 = t2 * t;
    float a = -0.5 * t + t2 - 0.5 * t3;
    float b = 1 - 2.5 * t2 + 1.5 * t3;
    float c = 0.5 * t + 2 * t2 - 1.5 * t3;
    w = float3(a, b + c, 0.5 * (t3 - t2));
    middle = c / w.y;
  }

  float3 cubic(float2 uv) {
    float2 p = uv * sourceSize - 0.5;
    float2 base = floor(p) + 0.5;
    float3 wx, wy;
    float innerX, innerY;
    cubicWeights(frac(p.x), wx, innerX);
    cubicWeights(frac(p.y), wy, innerY);
    float3 x = (base.x + float3(-1, innerX, 2)) / sourceSize.x;
    float3 y = (base.y + float3(-1, innerY, 2)) / sourceSize.y;
    float3 result = 0;
    [unroll] for (uint row = 0; row < 3; ++row) {
      [unroll] for (uint col = 0; col < 3; ++col) {
        result += wx[col] * wy[row] * sampleVideo(float2(x[col], y[row]));
      }
    }
    return saturate(result);
  }

  float4 PS(Vertex vertex) : SV_Target {
    float2 uv = vertex.uv;
    float3 center = scale == 0 ? sampleVideo(uv) : cubic(uv);
    if (sharpness == 0) return float4(center, 1);
    float2 step = 1 / sourceSize;
    float3 left = sampleVideo(uv - float2(step.x, 0));
    float3 right = sampleVideo(uv + float2(step.x, 0));
    float3 top = sampleVideo(uv - float2(0, step.y));
    float3 bottom = sampleVideo(uv + float2(0, step.y));
    float3 lo = min(center, min(min(left, right), min(top, bottom)));
    float3 hi = max(center, max(max(left, right), max(top, bottom)));
    float3 contrast = sqrt(saturate(min(lo, 1 - hi) / max(hi, 1.0 / 255)));
    float3 weight = -0.12 * sharpness * contrast;
    float3 rgb = (center + weight * (left + right + top + bottom)) / (1 + 4 * weight);
    return float4(clamp(rgb, lo, hi), 1);
  }
)hlsl";

}  // namespace nexdesk
#endif  // RUNNER_VIDEO_SHADER_H_
