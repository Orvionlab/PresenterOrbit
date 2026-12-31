// FFmpeg owns every codec object. The synchronous ABI passes stream metadata and borrowed rows:
// RGB24 for SDR, YUV444P16 with a color description for HDR.
#include <errno.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/display.h>
#include <libavutil/dovi_meta.h>
#include <libavutil/hwcontext.h>
#include <libavutil/mastering_display_metadata.h>
#include <libavutil/opt.h>
#include <libavutil/pixdesc.h>
#include <libswscale/swscale.h>

#ifdef _WIN32
#define EXPORT __declspec(dllexport)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
static SRWLOCK device_lock = SRWLOCK_INIT;
#define LOCK() AcquireSRWLockExclusive(&device_lock)
#define UNLOCK() ReleaseSRWLockExclusive(&device_lock)
#else
#define EXPORT __attribute__((visibility("default")))
#include <pthread.h>
static pthread_mutex_t device_lock = PTHREAD_MUTEX_INITIALIZER;
#define LOCK() pthread_mutex_lock(&device_lock)
#define UNLOCK() pthread_mutex_unlock(&device_lock)
#endif

// Creating an accelerator device costs about 200 ms, so decoders share one. Its own lock serializes device access.
static AVBufferRef *shared_device;
static enum AVHWDeviceType shared_type = AV_HWDEVICE_TYPE_NONE;

static AVBufferRef *device(enum AVHWDeviceType type) {
    AVBufferRef *result = NULL;
    LOCK();
    if (!shared_device || shared_type != type) {
        AVBufferRef *created = NULL;
        if (av_hwdevice_ctx_create(&created, type, NULL, NULL, 0) >= 0) {
            av_buffer_unref(&shared_device);
            shared_device = created;
            shared_type = type;
        }
    }
    if (shared_device && shared_type == type) result = av_buffer_ref(shared_device);
    UNLOCK();
    return result;
}

// A device that failed before its first frame may be lost (a driver reset); the next decoder creates a new one.
static void forget_device(const AVBufferRef *failed) {
    LOCK();
    if (failed && shared_device && shared_device->data == failed->data) av_buffer_unref(&shared_device);
    UNLOCK();
}

enum { COLOR_SDR, COLOR_PQ, COLOR_HLG, COLOR_DOLBY_VISION };

// How to read HDR rows. The host compares it bytewise to reuse its lookup table, so it has no padding.
typedef struct {
    int kind, full_range, bt709_matrix, pivots[3];
    int mmr_order[3][AV_DOVI_MAX_PIECES]; // 0 for a polynomial
    double peak_nits, code_max;           // peak 0 when the file gives none
    double pivot[3][AV_DOVI_MAX_PIECES + 1];
    double coef[3][AV_DOVI_MAX_PIECES][22]; // the constant first
    double ycc_to_rgb[9], ycc_offset[3], rgb_to_lms[9];
} Color;

typedef int (*Send)(void *, const uint8_t *const *, const int *, int, int, double, double, int, const Color *);
// Whether playback is already past a frame that ends at this position, so it need not be converted.
typedef int (*Late)(void *, double);

typedef struct {
    enum AVPixelFormat format;
    AVBufferRef *device;
} Hardware;

static enum AVPixelFormat choose_format(AVCodecContext *ctx, const enum AVPixelFormat *formats) {
    Hardware *hw = ctx->opaque;
    for (; *formats != AV_PIX_FMT_NONE; ++formats)
        if (*formats == hw->format) return *formats;
    return AV_PIX_FMT_NONE;
}

static int enable_hardware(AVCodecContext *ctx, const AVCodec *codec, Hardware *hw) {
    for (int i = 0; ; ++i) {
        const AVCodecHWConfig *config = avcodec_get_hw_config(codec, i);
        if (!config) return AVERROR(ENOSYS);
        if (!(config->methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX)) continue;
#ifdef _WIN32
        if (config->device_type != AV_HWDEVICE_TYPE_D3D11VA) continue;
#elif defined(__APPLE__)
        if (config->device_type != AV_HWDEVICE_TYPE_VIDEOTOOLBOX) continue;
#else
        if (config->device_type != AV_HWDEVICE_TYPE_VAAPI &&
            config->device_type != AV_HWDEVICE_TYPE_CUDA) continue;
#endif
        hw->device = device(config->device_type);
        if (!hw->device) continue;
        hw->format = config->pix_fmt;
        ctx->opaque = hw;
        ctx->get_format = choose_format;
        ctx->hw_device_ctx = av_buffer_ref(hw->device);
        return ctx->hw_device_ctx ? 0 : AVERROR(ENOMEM);
    }
}

static const uint8_t *side_data(const AVStream *stream, enum AVPacketSideDataType type, size_t needed) {
#if LIBAVFORMAT_VERSION_MAJOR >= 61
    const AVPacketSideData *side = av_packet_side_data_get(stream->codecpar->coded_side_data,
        stream->codecpar->nb_coded_side_data, type);
    return side && side->size >= needed ? side->data : NULL;
#else
    size_t size = 0;
    const uint8_t *data = av_stream_get_side_data(stream, type, &size);
    return size >= needed ? data : NULL;
#endif
}

static int rotation(const AVStream *stream) {
    const uint8_t *matrix = side_data(stream, AV_PKT_DATA_DISPLAYMATRIX, 9 * sizeof(int32_t));
    double angle = matrix ? -av_display_rotation_get((const int32_t *)matrix) : 0;
    return isfinite(angle) ? ((int)lround(angle / 90) + 4) % 4 : 0;
}

typedef struct {
    struct SwsContext *context;
    int src_w, src_h, src_format, w, h, format, full_range;
} Scaler;

// sws_getCachedContext cannot request threads, and one thread barely converts 4K at 60 fps.
static int prepare_scaler(Scaler *scale, const AVFrame *src, int w, int h, int format, int full_range) {
    if (scale->context && scale->src_w == src->width && scale->src_h == src->height &&
        scale->src_format == src->format && scale->w == w && scale->h == h &&
        scale->format == format && scale->full_range == full_range) return 0;
    sws_freeContext(scale->context);
    scale->context = sws_alloc_context();
    if (!scale->context) return AVERROR(ENOMEM);
    const struct { const char *name; int value; } options[] = {
        {"srcw", src->width}, {"srch", src->height}, {"src_format", src->format},
        {"dstw", w}, {"dsth", h}, {"dst_format", format},
        {"src_range", full_range}, {"dst_range", full_range},
        {"sws_flags", SWS_BICUBIC}, {"threads", 4},
    };
    int ret = 0;
    for (size_t i = 0; ret >= 0 && i < sizeof options / sizeof *options; ++i)
        ret = av_opt_set_int(scale->context, options[i].name, options[i].value, 0);
    if (ret >= 0) ret = sws_init_context(scale->context, NULL, NULL);
    if (ret < 0) {
        sws_freeContext(scale->context);
        scale->context = NULL;
        return ret;
    }
    scale->src_w = src->width;
    scale->src_h = src->height;
    scale->src_format = src->format;
    scale->w = w;
    scale->h = h;
    scale->format = format;
    scale->full_range = full_range;
    return 0;
}

// Dolby Vision without a base layer that other players understand.
static int dolby_vision_only(const AVStream *stream) {
    const AVDOVIDecoderConfigurationRecord *dovi = (const void *)side_data(stream, AV_PKT_DATA_DOVI_CONF, sizeof *dovi);
    return dovi && dovi->dv_bl_signal_compatibility_id == 0;
}

static void describe_dolby_vision(const AVDOVIMetadata *dovi, Color *color) {
    const AVDOVIRpuDataHeader *header = av_dovi_get_header(dovi);
    const AVDOVIDataMapping *mapping = av_dovi_get_mapping(dovi);
    const AVDOVIColorMetadata *meta = av_dovi_get_color(dovi);
    double unit = ldexp(1, -header->coef_log2_denom);
    color->kind = COLOR_DOLBY_VISION;
    color->code_max = ldexp(1, header->bl_bit_depth) - 1;
    for (int c = 0; c < 3; ++c) {
        const AVDOVIReshapingCurve *curve = &mapping->curves[c];
        color->pivots[c] = FFMIN(curve->num_pivots, AV_DOVI_MAX_PIECES + 1);
        for (int i = 0; i < color->pivots[c]; ++i) color->pivot[c][i] = curve->pivots[i] / color->code_max;
        for (int i = 0; i + 1 < color->pivots[c]; ++i) {
            double *coef = color->coef[c][i];
            if (curve->mapping_idc[i] == AV_DOVI_MAPPING_MMR) {
                color->mmr_order[c][i] = FFMIN(curve->mmr_order[i], 3);
                coef[0] = curve->mmr_constant[i] * unit;
                for (int k = 0; k < color->mmr_order[c][i] * 7; ++k)
                    coef[k + 1] = curve->mmr_coef[i][k / 7][k % 7] * unit;
            } else {
                for (int k = 0; k <= FFMIN(curve->poly_order[i], 2); ++k) coef[k] = curve->poly_coef[i][k] * unit;
            }
        }
    }
    for (int i = 0; i < 9; ++i) {
        color->ycc_to_rgb[i] = av_q2d(meta->ycc_to_rgb_matrix[i]);
        color->rgb_to_lms[i] = av_q2d(meta->rgb_to_lms_matrix[i]);
    }
    for (int i = 0; i < 3; ++i) color->ycc_offset[i] = av_q2d(meta->ycc_to_rgb_offset[i]);
    double e = pow(meta->source_max_pq / 4095.0, 32 / 2523.0);
    color->peak_nits = 10000 * pow(fmax(e - 3424 / 4096.0, 0) / (2413 / 128.0 - 2392 / 128.0 * e), 16384 / 2610.0);
}

static void describe_color(const AVStream *stream, const AVFrame *src, Color *color) {
    const AVFrameSideData *side = av_frame_get_side_data(src, AV_FRAME_DATA_DOVI_METADATA);
    // A frame whose metadata was lost keeps the description of the frame before it.
    if (!side && color->kind == COLOR_DOLBY_VISION) return;
    memset(color, 0, sizeof *color);
    enum AVColorTransferCharacteristic transfer = src->color_trc != AVCOL_TRC_UNSPECIFIED
        ? src->color_trc : stream->codecpar->color_trc;
    const AVPixFmtDescriptor *format = av_pix_fmt_desc_get(src->format);
    color->full_range = src->color_range == AVCOL_RANGE_JPEG && !(format && format->flags & AV_PIX_FMT_FLAG_RGB);
    color->bt709_matrix = src->colorspace == AVCOL_SPC_BT709;
    if (side && dolby_vision_only(stream)) {
        describe_dolby_vision((const AVDOVIMetadata *)side->data, color);
        return;
    }
    if (transfer == AVCOL_TRC_ARIB_STD_B67) color->kind = COLOR_HLG;
    if (transfer != AVCOL_TRC_SMPTE2084) return;
    color->kind = COLOR_PQ;
    if ((side = av_frame_get_side_data(src, AV_FRAME_DATA_MASTERING_DISPLAY_METADATA))) {
        const AVMasteringDisplayMetadata *mastering = (const void *)side->data;
        if (mastering->has_luminance && mastering->max_luminance.den) color->peak_nits = av_q2d(mastering->max_luminance);
    }
    if ((side = av_frame_get_side_data(src, AV_FRAME_DATA_CONTENT_LIGHT_LEVEL))) {
        const AVContentLightMetadata *light = (const void *)side->data;
        if (light->MaxCLL) color->peak_nits = light->MaxCLL;
    }
}

static int convert(Scaler *scale, AVFrame *rgb, const AVFrame *src,
                   int max_w, int max_h, const Color *color) {
    int format = color->kind == COLOR_SDR ? AV_PIX_FMT_RGB24 : AV_PIX_FMT_YUV444P16LE;
    int w = src->width, h = src->height;
    if (w < 1 || h < 1 || w > 8192 || h > 8192) return AVERROR_INVALIDDATA;
    if (max_w && max_h) {
        double ratio = fmin((double)max_w / w, (double)max_h / h);
        w = (int)fmax(1, round(w * ratio));
        h = (int)fmax(1, round(h * ratio));
    }
    if (w < 1 || h < 1 || w > 8192 || h > 8192 || (int64_t)w*h*3 > 128*1024*1024)
        return AVERROR_INVALIDDATA;
    if (rgb->width != w || rgb->height != h || rgb->format != format) {
        av_frame_unref(rgb);
        rgb->format = format;
        rgb->width = w;
        rgb->height = h;
        int ret = av_frame_get_buffer(rgb, 32);
        if (ret < 0) return ret;
    }
    int ret = prepare_scaler(scale, src, w, h, format, color->full_range);
    if (ret < 0) return ret;
    const AVPixFmtDescriptor *source = av_pix_fmt_desc_get(src->format);
    if (color->kind != COLOR_SDR && !(source && source->flags & AV_PIX_FMT_FLAG_RGB)) {
        // YUV keeps its code values here; the host applies the matrix together with the tone mapping.
        ret = sws_scale_frame(scale->context, rgb, src);
        return ret < 0 ? ret : 0;
    }
    const int *coeff = sws_getCoefficients(src->colorspace == AVCOL_SPC_UNSPECIFIED
        ? SWS_CS_DEFAULT : src->colorspace);
    if (color->kind != COLOR_SDR) coeff = sws_getCoefficients(color->bt709_matrix ? SWS_CS_ITU709 : SWS_CS_BT2020);
    ret = sws_setColorspaceDetails(scale->context, coeff, src->color_range == AVCOL_RANGE_JPEG,
        coeff, color->kind == COLOR_SDR, 0, 1 << 16, 1 << 16);
    if (ret < 0) return ret;
    ret = sws_scale_frame(scale->context, rgb, src);
    return ret < 0 ? ret : 0;
}

// Keeps FFmpeg's configure line in this binary, where packaging verifies the shipped build options.
EXPORT const char *orbit_video_configuration_v1(void) {
    return avutil_configuration();
}

// Creates the shared device ahead of the first clip, so live playback does not wait for it.
EXPORT void orbit_video_prepare_v1(void) {
#ifdef _WIN32
    enum AVHWDeviceType type = AV_HWDEVICE_TYPE_D3D11VA;
#elif defined(__APPLE__)
    enum AVHWDeviceType type = AV_HWDEVICE_TYPE_VIDEOTOOLBOX;
#else
    enum AVHWDeviceType type = AV_HWDEVICE_TYPE_VAAPI;
#endif
    AVBufferRef *prepared = device(type);
    av_buffer_unref(&prepared);
}

// One stream as ffprobe reports it. A duration of -1 means the stream or container gives none.
typedef struct {
    int present, video;
    char codec[32];
    int width, height;
    double duration;
    int fps_num, fps_den;
    char transfer[32];
    int channels, sample_rate;
} StreamInfo;

typedef struct {
    StreamInfo main, audio;
    double format_duration;
} MediaInfo;

static void describe(const AVStream *stream, StreamInfo *info) {
    const AVCodecParameters *par = stream->codecpar;
    const AVCodecDescriptor *descriptor = avcodec_descriptor_get(par->codec_id);
    const char *transfer = par->color_trc == AVCOL_TRC_UNSPECIFIED ? NULL : av_color_transfer_name(par->color_trc);
    // It usually carries no transfer tag.
    if (dolby_vision_only(stream)) transfer = "dolby-vision";
    info->present = 1;
    info->video = par->codec_type == AVMEDIA_TYPE_VIDEO;
    snprintf(info->codec, sizeof info->codec, "%s", descriptor ? descriptor->name : "unknown");
    info->width = par->width;
    info->height = par->height;
    info->duration = stream->duration != AV_NOPTS_VALUE ? stream->duration * av_q2d(stream->time_base) : -1;
    info->fps_num = stream->avg_frame_rate.num;
    info->fps_den = stream->avg_frame_rate.den;
    snprintf(info->transfer, sizeof info->transfer, "%s", transfer ? transfer : "");
    info->channels = par->ch_layout.nb_channels;
    info->sample_rate = par->sample_rate;
}

// Restrict development SDKs to the same local file protocol as the packaged library.
static int open_media(AVFormatContext **input, const char *path) {
    AVDictionary *options = NULL;
    int ret = av_dict_set(&options, "protocol_whitelist", "file", 0);
    if (ret >= 0) ret = avformat_open_input(input, path, NULL, &options);
    av_dict_free(&options);
    return ret;
}

// The main stream is the first video stream that is not cover art, else the first audio stream, as for ffprobe users.
EXPORT int orbit_video_probe_v1(const char *path, MediaInfo *info, char *error, size_t capacity) {
    AVFormatContext *input = NULL;
    memset(info, 0, sizeof *info);
    int ret = open_media(&input, path);
    if (ret >= 0) ret = avformat_find_stream_info(input, NULL);
    if (ret >= 0) {
        const AVStream *main = NULL, *audio = NULL;
        for (unsigned i = 0; i < input->nb_streams; i++) {
            const AVStream *stream = input->streams[i];
            enum AVMediaType type = stream->codecpar->codec_type;
            if (!main && type == AVMEDIA_TYPE_VIDEO && !(stream->disposition & AV_DISPOSITION_ATTACHED_PIC))
                main = stream;
            if (!audio && type == AVMEDIA_TYPE_AUDIO) audio = stream;
        }
        if (!main) main = audio;
        if (main) describe(main, &info->main);
        if (audio) describe(audio, &info->audio);
        info->format_duration = input->duration != AV_NOPTS_VALUE ? (double)input->duration / AV_TIME_BASE : -1;
        ret = 0;
    }
    avformat_close_input(&input);
    if (ret < 0) av_strerror(ret, error, capacity);
    return ret;
}

#define CHECK(call) do { ret = (call); if (ret < 0) goto done; } while (0)

EXPORT int orbit_video_decode_v3(const char *path, double start, int loop, int hardware,
    int max_w, int max_h, void *user, void *token, int (*cancel)(void *), Send send, Late late, char *error, size_t capacity) {
    AVFormatContext *input = avformat_alloc_context();
    AVCodecContext *ctx = NULL;
    const AVCodec *codec = NULL;
    AVPacket *packet = av_packet_alloc();
    AVFrame *frame = av_frame_alloc(), *cpu = av_frame_alloc(), *rgb = av_frame_alloc();
    AVFrame *held = av_frame_alloc();
    Scaler scale = {0};
    Color color = {0};
    Hardware hw = {0};
    int ret = AVERROR(ENOMEM), emitted = 0;
    if (!input || !packet || !frame || !cpu || !rgb || !held) goto done;
    input->probesize = 32768;
    CHECK(open_media(&input, path));
    CHECK(avformat_find_stream_info(input, NULL));
    CHECK(av_find_best_stream(input, AVMEDIA_TYPE_VIDEO, -1, -1, &codec, 0));
    int index = ret;
    AVStream *stream = input->streams[index];
    int turns = rotation(stream);
    ctx = avcodec_alloc_context3(codec);
    if (!ctx) { ret = AVERROR(ENOMEM); goto done; }
    CHECK(avcodec_parameters_to_context(ctx, stream->codecpar));
    ctx->pkt_timebase = stream->time_base;
    ctx->thread_type = FF_THREAD_SLICE;
    ctx->thread_count = 4;
    ctx->max_pixels = 8192LL * 8192;
    ctx->extra_hw_frames = 1; // held keeps a surface out of the decoder's fixed pool.
    if (hardware) CHECK(enable_hardware(ctx, codec, &hw));
    CHECK(avcodec_open2(ctx, codec, NULL));
    double unit = av_q2d(stream->time_base);
    double duration = input->duration > 0 ? (double)input->duration / AV_TIME_BASE :
        (stream->duration > 0 ? stream->duration * unit : 0);
    int64_t origin = input->start_time != AV_NOPTS_VALUE ?
        av_rescale_q(input->start_time, AV_TIME_BASE_Q, stream->time_base) :
        (stream->start_time != AV_NOPTS_VALUE ? stream->start_time : 0);
    double offset = 0;
    for (;;) {
        if (start > 0 || offset > 0) {
            double target = start / unit + (double)origin;
            if (!isfinite(target) || target >= (double)INT64_MAX || target < (double)INT64_MIN) {
                ret = AVERROR(EINVAL); goto done;
            }
            CHECK(av_seek_frame(input, index, (int64_t)floor(target), AVSEEK_FLAG_BACKWARD));
            avcodec_flush_buffers(ctx);
        }
        int draining = 0, sent = 0;
        while (!cancel(token)) {
            ret = avcodec_receive_frame(ctx, frame);
            int final = 0;
            if (ret == AVERROR_EOF) {
                // The clip must end on its real last frame, even when that frame came too late.
                if (loop || !held->buf[0]) break;
                av_frame_move_ref(frame, held);
                final = 1;
                ret = 0;
            }
            if (ret == AVERROR(EAGAIN)) {
                if (draining) { ret = AVERROR_INVALIDDATA; goto done; }
                ret = av_read_frame(input, packet);
                if (ret == AVERROR_EOF) {
                    draining = 1;
                    CHECK(avcodec_send_packet(ctx, NULL));
                } else {
                    if (ret < 0) goto done;
                    if (packet->stream_index == index) CHECK(avcodec_send_packet(ctx, packet));
                    av_packet_unref(packet);
                }
                continue;
            }
            if (ret < 0) goto done;
            int64_t pts = frame->best_effort_timestamp;
            if (pts == AV_NOPTS_VALUE) { ret = AVERROR_INVALIDDATA; goto done; }
            double seconds = ((double)pts - (double)origin) * unit;
            if (seconds + 0.000001 < start) { av_frame_unref(frame); continue; }
            av_frame_unref(held);
            if (!final && frame->duration > 0 && late(user, seconds + offset + frame->duration * unit)) {
                av_frame_move_ref(held, frame);
                sent = 1;
                continue;
            }
            AVFrame *src = frame;
            if (frame->hw_frames_ctx) {
                CHECK(av_hwframe_transfer_data(cpu, frame, 0));
                CHECK(av_frame_copy_props(cpu, frame));
                src = cpu;
            }
            describe_color(stream, src, &color);
            CHECK(convert(&scale, rgb, src, turns % 2 ? max_h : max_w, turns % 2 ? max_w : max_h, &color));
            av_frame_unref(cpu);
            av_frame_unref(frame);
            sent = 1;
            emitted = 1;
            if (!send(user, (const uint8_t *const *)rgb->data, rgb->linesize, rgb->width, rgb->height,
                      seconds + offset, duration, turns, &color)) { ret = 0; goto done; }
        }
        if (cancel(token) || !loop || !sent || duration <= 0) { ret = 0; break; }
        av_frame_unref(held);
        offset += duration;
        start = 0;
    }
done:
    if (ret < 0) av_strerror(ret, error, capacity);
    if (ret < 0 && hardware && !emitted) forget_device(hw.device);
    sws_freeContext(scale.context);
    av_frame_free(&held);
    av_frame_free(&rgb);
    av_frame_free(&cpu);
    av_frame_free(&frame);
    av_packet_free(&packet);
    avcodec_free_context(&ctx);
    av_buffer_unref(&hw.device);
    avformat_close_input(&input);
    return ret;
}
