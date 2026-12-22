// FFmpeg owns every codec object. The synchronous ABI passes stream metadata and borrowed RGB rows.
#include <errno.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/display.h>
#include <libavutil/hwcontext.h>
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

typedef int (*Send)(void *, const uint8_t *, int, int, int, double, double, int);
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

static int rotation(const AVStream *stream) {
#if LIBAVFORMAT_VERSION_MAJOR >= 61
    const AVPacketSideData *side = av_packet_side_data_get(stream->codecpar->coded_side_data,
        stream->codecpar->nb_coded_side_data, AV_PKT_DATA_DISPLAYMATRIX);
    const uint8_t *matrix = side && side->size >= 9 * sizeof(int32_t) ? side->data : NULL;
#else
    size_t size = 0;
    const uint8_t *matrix = av_stream_get_side_data(stream, AV_PKT_DATA_DISPLAYMATRIX, &size);
    if (size < 9 * sizeof(int32_t)) matrix = NULL;
#endif
    double angle = matrix ? -av_display_rotation_get((const int32_t *)matrix) : 0;
    return isfinite(angle) ? ((int)lround(angle / 90) + 4) % 4 : 0;
}

static int convert(struct SwsContext **scale, AVFrame *rgb, const AVFrame *src,
                   int max_w, int max_h) {
    int w = src->width, h = src->height;
    if (w < 1 || h < 1 || w > 8192 || h > 8192) return AVERROR_INVALIDDATA;
    if (max_w && max_h) {
        double ratio = fmin((double)max_w / w, (double)max_h / h);
        w = (int)fmax(1, round(w * ratio));
        h = (int)fmax(1, round(h * ratio));
    }
    if (w < 1 || h < 1 || w > 8192 || h > 8192 || (int64_t)w*h*3 > 128*1024*1024)
        return AVERROR_INVALIDDATA;
    if (rgb->width != w || rgb->height != h) {
        av_frame_unref(rgb);
        rgb->format = AV_PIX_FMT_RGB24;
        rgb->width = w;
        rgb->height = h;
        int ret = av_frame_get_buffer(rgb, 32);
        if (ret < 0) return ret;
    }
    *scale = sws_getCachedContext(*scale, src->width, src->height, src->format,
        w, h, AV_PIX_FMT_RGB24, SWS_BICUBIC, NULL, NULL, NULL);
    if (!*scale) return AVERROR(ENOMEM);
    const int *coeff = sws_getCoefficients(src->colorspace == AVCOL_SPC_UNSPECIFIED
        ? SWS_CS_DEFAULT : src->colorspace);
    int ret = sws_setColorspaceDetails(*scale, coeff, src->color_range == AVCOL_RANGE_JPEG,
        coeff, 1, 0, 1 << 16, 1 << 16);
    if (ret < 0) return ret;
    ret = sws_scale(*scale, (const uint8_t *const *)src->data, src->linesize, 0,
        src->height, rgb->data, rgb->linesize);
    return ret == h ? 0 : AVERROR_INVALIDDATA;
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

EXPORT int orbit_video_decode_v2(const char *path, double start, int loop, int hardware,
    int max_w, int max_h, void *user, void *token, int (*cancel)(void *), Send send, Late late, char *error, size_t capacity) {
    AVFormatContext *input = avformat_alloc_context();
    AVCodecContext *ctx = NULL;
    const AVCodec *codec = NULL;
    AVPacket *packet = av_packet_alloc();
    AVFrame *frame = av_frame_alloc(), *cpu = av_frame_alloc(), *rgb = av_frame_alloc();
    AVFrame *held = av_frame_alloc();
    struct SwsContext *scale = NULL;
    Hardware hw = {0};
    int ret = AVERROR(ENOMEM), emitted = 0;
    if (!input || !packet || !frame || !cpu || !rgb || !held) goto done;
    input->interrupt_callback.callback = cancel;
    input->interrupt_callback.opaque = token;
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
            CHECK(convert(&scale, rgb, src, turns % 2 ? max_h : max_w, turns % 2 ? max_w : max_h));
            av_frame_unref(cpu);
            av_frame_unref(frame);
            sent = 1;
            emitted = 1;
            if (!send(user, rgb->data[0], rgb->width, rgb->height, rgb->linesize[0],
                      seconds + offset, duration, turns)) { ret = 0; goto done; }
        }
        if (cancel(token) || !loop || !sent || duration <= 0) { ret = 0; break; }
        av_frame_unref(held);
        offset += duration;
        start = 0;
    }
done:
    if (ret < 0) av_strerror(ret, error, capacity);
    if (ret < 0 && hardware && !emitted) forget_device(hw.device);
    sws_freeContext(scale);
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
