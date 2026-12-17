#define ORT_API_MANUAL_INIT
#include "onnxruntime_cxx_api.h"
#include <algorithm>
#if defined(__aarch64__)
#include <arm_neon.h>
#include <asm/hwcap.h>
#include <sys/auxv.h>
#else
using float16_t = _Float16;
#endif

namespace {

#if defined(__aarch64__)
const bool hasFp16 = (getauxval(AT_HWCAP) & HWCAP_ASIMDHP) != 0;
#endif


struct Activation {
    const float16_t *x, *erf;
    float16_t *out;
#if defined(__aarch64__)
    __attribute__((target("fullfp16")))
    static void accelerated(void *opaque, size_t r) {
        const auto &a = *static_cast<Activation *>(opaque);
        for (size_t i = r * 4096; i < (r + 1) * 4096; i += 8) {
            const auto offset = vaddq_f16(vld1q_f16(a.erf + i), vdupq_n_f16(1));
            const auto product = vmulq_f16(vld1q_f16(a.x + i), offset);
            vst1q_f16(a.out + i, vmulq_n_f16(product, 0.5));
        }
    }
#endif

    static void chunk(void *opaque, size_t r) {
#if defined(__aarch64__)
        if (hasFp16) return accelerated(opaque, r);
#endif
        const auto &a = *static_cast<Activation *>(opaque);
        for (size_t i = r * 4096; i < (r + 1) * 4096; ++i) {
            const float16_t offset = a.erf[i] + 1.0f;
            const float16_t product = a.x[i] * offset;
            a.out[i] = product * 0.5f;
        }
    }
    void Compute(OrtKernelContext *raw) {
        Ort::KernelContext ctx(raw);
        auto info = ctx.GetInput(0).GetTensorTypeAndShapeInfo();
        if (info.GetElementCount() % 4096 ||
            info.GetElementCount() != ctx.GetInput(1).GetTensorTypeAndShapeInfo().GetElementCount())
            throw std::invalid_argument("Unexpected GELU tensor shape");
        auto target = ctx.GetOutput(0, info.GetShape());
        Activation a{ctx.GetInput(0).GetTensorData<float16_t>(), ctx.GetInput(1).GetTensorData<float16_t>(),
                     target.GetTensorMutableData<float16_t>()};
        ctx.ParallelFor(chunk, info.GetElementCount() / 4096, 0, &a);
    }
};

struct ActivationOp : Ort::CustomOpBase<ActivationOp, Activation> {
    void *CreateKernel(const OrtApi &, const OrtKernelInfo *) const { return new Activation(); }
    const char *GetName() const { return "FinishGelu"; }
    size_t GetInputTypeCount() const { return 2; }
    size_t GetOutputTypeCount() const { return 1; }
    ONNXTensorElementDataType GetInputType(size_t) const { return ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT16; }
    ONNXTensorElementDataType GetOutputType(size_t) const { return ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT16; }
};

template <size_t side> struct Shift {
    static constexpr size_t cols = side * side;
    const float16_t *scores, *height, *width;
    float *out;
#if defined(__aarch64__)
    __attribute__((target("fullfp16")))
    static void accelerated(void *opaque, size_t r) {
        auto &a = *static_cast<Shift *>(opaque);
        const auto *src = a.scores + r * cols;
        const auto *w = a.width + r * side;
        auto *dst = a.out + r * cols;
        alignas(64) float16_t buffer[cols];
        auto mx = vdupq_n_f16(-65504);
        for (size_t i = 0; i < side; ++i) {
            const auto h = vdupq_n_f16(a.height[r * side + i]);
            // In a 14-wide window the last vector overlaps two elements of the first.
            for (size_t off = 0; off < side; off += 8) {
                const size_t j = std::min(off, side - 8);
                const size_t k = i * side + j;
                auto val = vaddq_f16(vaddq_f16(vld1q_f16(src + k), h), vld1q_f16(w + j));
                vst1q_f16(buffer + k, val);
                mx = vmaxq_f16(mx, val);
            }
        }
        const auto maximum = vdupq_n_f16(vmaxvq_f16(mx));
        for (size_t off = 0; off < cols; off += 8) {
            const size_t j = std::min(off, cols - 8);
            const auto val = vsubq_f16(vld1q_f16(buffer + j), maximum);
            vst1q_f32(dst + j, vcvt_f32_f16(vget_low_f16(val)));
            vst1q_f32(dst + j + 4, vcvt_f32_f16(vget_high_f16(val)));
        }
    }
#endif

    static void row(void *opaque, size_t r) {
#if defined(__aarch64__)
        if (hasFp16) return accelerated(opaque, r);
#endif
        const auto &a = *static_cast<Shift *>(opaque);
        float16_t buffer[cols];
        float maximum = -65504;
        for (size_t i = 0; i < cols; ++i) {
            const float16_t h = a.scores[r * cols + i] + a.height[r * side + i / side];
            buffer[i] = h + a.width[r * side + i % side];
            maximum = std::max(maximum, static_cast<float>(buffer[i]));
        }
        for (size_t i = 0; i < cols; ++i) {
            a.out[r * cols + i] = static_cast<float16_t>(buffer[i] - maximum);
        }
    }
};
template <size_t cols> struct Normalize {
    const float *exp, *sum;
    float16_t *out;
#if defined(__aarch64__)
    __attribute__((target("fullfp16")))
    static void accelerated(void *opaque, size_t r) {
        auto &a = *static_cast<Normalize *>(opaque);
        const auto divisor = vdupq_n_f16(static_cast<float16_t>(a.sum[r]));
        const auto *src = a.exp + r * cols;
        auto *dst = a.out + r * cols;
        for (size_t off = 0; off < cols; off += 8) {
            const size_t j = std::min(off, cols - 8);
            auto lo = vcvt_f16_f32(vld1q_f32(src + j));
            auto hi = vcvt_f16_f32(vld1q_f32(src + j + 4));
            vst1q_f16(dst + j, vdivq_f16(vcombine_f16(lo, hi), divisor));
        }
    }
#endif

    static void row(void *opaque, size_t r) {
#if defined(__aarch64__)
        if (hasFp16) return accelerated(opaque, r);
#endif
        const auto &a = *static_cast<Normalize *>(opaque);
        const float16_t divisor = a.sum[r];
        for (size_t i = r * cols; i < (r + 1) * cols; ++i) {
            const float16_t value = a.exp[i];
            a.out[i] = value / divisor;
        }
    }
};

template <bool shift> struct Kernel {
    template <size_t side> void run(OrtKernelContext *raw) {
        constexpr size_t cols = side * side;
        Ort::KernelContext ctx(raw);
        auto src = ctx.GetInput(0);
        auto dims = src.GetTensorTypeAndShapeInfo().GetShape();
        size_t n = src.GetTensorTypeAndShapeInfo().GetElementCount() / cols;
        auto size = [&](size_t i) { return ctx.GetInput(i).GetTensorTypeAndShapeInfo().GetElementCount(); };
        if (size(1) != n * (shift ? side : 1) || (shift && size(2) != n * side))
            throw std::invalid_argument("Unexpected attention bias or sum shape");
        auto out = ctx.GetOutput(0, dims);
        if constexpr (shift) {
            Shift<side> a{src.GetTensorData<float16_t>(), ctx.GetInput(1).GetTensorData<float16_t>(),
                          ctx.GetInput(2).GetTensorData<float16_t>(), out.GetTensorMutableData<float>()};
            ctx.ParallelFor(Shift<side>::row, n, 0, &a);
        } else {
            Normalize<cols> a{src.GetTensorData<float>(), ctx.GetInput(1).GetTensorData<float>(),
                              out.GetTensorMutableData<float16_t>()};
            ctx.ParallelFor(Normalize<cols>::row, n, 0, &a);
        }
    }
    void Compute(OrtKernelContext *raw) {
        auto dims = Ort::KernelContext(raw).GetInput(0).GetTensorTypeAndShapeInfo().GetShape();
        if (dims.empty() || (dims.back() != 196 && dims.back() != 16384))
            throw std::invalid_argument("Unexpected attention window");
        if (dims.back() == 196)
            run<14>(raw);
        else
            run<128>(raw);
    }
};
template <bool shift> struct Op : Ort::CustomOpBase<Op<shift>, Kernel<shift>> {
    void *CreateKernel(const OrtApi &, const OrtKernelInfo *) const { return new Kernel<shift>(); }
    const char *GetName() const { return shift ? "PositionShift" : "NormalizeHalf"; }
    size_t GetInputTypeCount() const { return shift ? 3 : 2; }
    size_t GetOutputTypeCount() const { return 1; }
    ONNXTensorElementDataType GetInputType(size_t) const {
        return shift ? ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT16 : ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT;
    }
    ONNXTensorElementDataType GetOutputType(size_t) const {
        return shift ? ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT : ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT16;
    }
};
} // namespace

extern "C" __attribute__((visibility("default"))) OrtStatus *ORT_API_CALL
RegisterCustomOps(OrtSessionOptions *opts, const OrtApiBase *base) {
    const OrtApi *api = base->GetApi(ORT_API_VERSION);
    if (!api) return base->GetApi(1)->CreateStatus(ORT_FAIL, "Unsupported ONNX Runtime version");
    Ort::InitApi(api);
    static ActivationOp activation;
    static Op<true> shift;
    static Op<false> normalize;
    static Ort::CustomOpDomain domain("svg.enc");
    static const bool registered = [] {
        domain.Add(&activation);
        domain.Add(&shift);
        domain.Add(&normalize);
        return true;
    }();
    return api->AddCustomOpDomain(opts, domain);
}
