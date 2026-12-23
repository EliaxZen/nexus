/* Camada fina sobre o FFmpeg: captura -> codificador e decodificador -> RGBA.
 * Uma única implementação para todos os sistemas; o que muda é o texto do filtro e o nome do codec. */
#include <libavcodec/avcodec.h>
#include <libavfilter/avfilter.h>
#include <libavfilter/buffersink.h>
#include <libavutil/hwcontext.h>
#include <libavutil/imgutils.h>
#include <libavutil/opt.h>
#include <libavutil/time.h>
#include <libswscale/swscale.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>
#ifdef _WIN32
#define COBJMACROS
#include <d3d11.h>
#include <libavutil/hwcontext_d3d11va.h>
#endif
#ifdef __ANDROID__
#include <libavcodec/jni.h>
void nx_set_jvm(void *vm) { av_jni_set_java_vm(vm, NULL); }
#endif

typedef struct NxEnc {
    AVFilterGraph *graph;
    AVFilterContext *sink;
    AVCodecContext *cc;
    AVFrame *frame, *last;
    AVPacket *pkt;
    int64_t t0, last_pts;
} NxEnc;

/* A primeira queixa do FFmpeg desde a última tentativa: é ela que diz a causa ("Failed to create Direct3D device
 * (887a0004)"); o código de erro sozinho costuma ser só "Unknown error". */
static char first_err[160];
static void on_log(void *ctx, int level, const char *fmt, va_list args) {
    if (level <= AV_LOG_ERROR && !first_err[0]) {
        va_list copy;
        va_copy(copy, args);
        vsnprintf(first_err, sizeof first_err, fmt, copy);
        va_end(copy);
        first_err[strcspn(first_err, "\r\n")] = 0;
    }
    av_log_default_callback(ctx, level, fmt, args);
}

static void put_err(char *out, int n, const char *what, int code) {
    char b[128] = "";
    if (code < 0) av_strerror(code, b, sizeof b);
    snprintf(out, n, first_err[0] ? "%s: %s; %s" : "%s: %s", what, b, first_err);
}

#ifdef _WIN32
/* A placa de vídeo para capturar. Sem driver (PC recém-formatado, máquina virtual), usa o desenho por software do Windows. */
static AVBufferRef *open_gpu(const char *codec) {
    AVBufferRef *d = NULL;
    if (av_hwdevice_ctx_create(&d, AV_HWDEVICE_TYPE_D3D11VA, NULL, NULL, 0) >= 0) return d;
    if (strcmp(codec, "libx264")) return NULL;
    /* O FFmpeg só cria dispositivos com vídeo por hardware; este é criado aqui e entregue a ele. */
    ID3D11Device *dev = NULL;
    HRESULT hr = D3D11CreateDevice(NULL, D3D_DRIVER_TYPE_WARP, NULL, D3D11_CREATE_DEVICE_BGRA_SUPPORT, NULL, 0, D3D11_SDK_VERSION, &dev, NULL, NULL);
    if (FAILED(hr)) return NULL;
    d = av_hwdevice_ctx_alloc(AV_HWDEVICE_TYPE_D3D11VA);
    if (!d) { ID3D11Device_Release(dev); return NULL; }
    AVD3D11VADeviceContext *c = ((AVHWDeviceContext *)d->data)->hwctx;
    c->device = dev; /* passa a ser do FFmpeg */
    ID3D11Device_GetImmediateContext(dev, &c->device_context);
    /* Sem as interfaces de vídeo ele recusa o dispositivo, embora capturar e copiar não as usem. Quem as usa é o
     * scale_d3d11 e os codificadores da placa, barrados acima. O que vai aqui só é liberado no fim. */
    ID3D11Device_AddRef(dev);
    c->video_device = (ID3D11VideoDevice *)dev;
    ID3D11DeviceContext_AddRef(c->device_context);
    c->video_context = (ID3D11VideoContext *)c->device_context;
    int r = av_hwdevice_ctx_init(d);
    if (r < 0) { av_log(NULL, AV_LOG_ERROR, "video por software recusado (%d)\n", r); av_buffer_unref(&d); }
    return d;
}
#endif

void nx_enc_close(NxEnc *e) {
    if (!e) return;
    avcodec_free_context(&e->cc);
    av_frame_free(&e->frame);
    av_frame_free(&e->last);
    av_packet_free(&e->pkt);
    avfilter_graph_free(&e->graph);
    av_free(e);
}

/* opts: "chave=valor:chave=valor", opções próprias de cada codificador */
NxEnc *nx_enc_open(const char *filter, const char *codec, const char *opts, int64_t bitrate, int fps, int gop,
                   char *err, int errn) {
    int r;
    NxEnc *e = av_mallocz(sizeof *e);
    AVFilterInOut *in = NULL, *out = NULL;
    AVDictionary *d = NULL;
    first_err[0] = 0;
    const AVCodec *c = avcodec_find_encoder_by_name(codec);
    if (!c) { put_err(err, errn, "codificador ausente", 0); goto fail; }
    e->frame = av_frame_alloc(); e->last = av_frame_alloc(); e->pkt = av_packet_alloc();
    e->graph = avfilter_graph_alloc();
    e->graph->nb_threads = 2;
    r = avfilter_graph_create_filter(&e->sink, avfilter_get_by_name("buffersink"), "out", NULL, NULL, e->graph);
    if (r < 0) { put_err(err, errn, "saida do filtro", r); goto fail; }
    in = avfilter_inout_alloc();
    in->name = av_strdup("out"); in->filter_ctx = e->sink; in->pad_idx = 0; in->next = NULL;
    r = avfilter_graph_parse_ptr(e->graph, filter, &in, &out, NULL);
    if (r < 0) { put_err(err, errn, "filtro de captura", r); goto fail; }
#ifdef _WIN32
    if (!strncmp(filter, "gfxcapture", 10)) {
        AVBufferRef *gpu = open_gpu(codec);
        if (!gpu) { put_err(err, errn, "placa de video", AVERROR(ENODEV)); goto fail; }
        for (unsigned i = 0; i < e->graph->nb_filters; i++)
            if (e->graph->filters[i]->filter->flags & AVFILTER_FLAG_HWDEVICE)
                e->graph->filters[i]->hw_device_ctx = av_buffer_ref(gpu);
        av_buffer_unref(&gpu);
        first_err[0] = 0;
    }
#endif
    r = avfilter_graph_config(e->graph, NULL);
    if (r < 0) { put_err(err, errn, "captura", r); goto fail; }

    e->cc = avcodec_alloc_context3(c);
    e->cc->width = av_buffersink_get_w(e->sink);
    e->cc->height = av_buffersink_get_h(e->sink);
    e->cc->pix_fmt = av_buffersink_get_format(e->sink);
    e->cc->time_base = (AVRational){1, 1000000};
    e->cc->framerate = (AVRational){fps, 1};
    e->cc->bit_rate = bitrate;
    e->cc->rc_max_rate = bitrate + bitrate / 4;
    e->cc->rc_buffer_size = (int)FFMIN(bitrate / 4, INT32_MAX); /* ~250 ms: segura a latência */
    e->cc->gop_size = gop;
    e->cc->max_b_frames = 0;
    e->cc->color_range = AVCOL_RANGE_MPEG;
    e->cc->colorspace = AVCOL_SPC_BT709;
    e->cc->color_primaries = AVCOL_PRI_BT709;
    e->cc->color_trc = AVCOL_TRC_BT709;
    e->cc->flags |= AV_CODEC_FLAG_LOW_DELAY;
    AVBufferRef *hw = av_buffersink_get_hw_frames_ctx(e->sink);
    if (hw) e->cc->hw_frames_ctx = av_buffer_ref(hw);
    av_dict_parse_string(&d, opts, "=", ":", 0);
    r = avcodec_open2(e->cc, c, &d);
    av_dict_free(&d);
    if (r < 0) { put_err(err, errn, codec, r); goto fail; }
    e->t0 = av_gettime_relative();
    e->last_pts = -1;
    return e;
fail:
    avfilter_inout_free(&in); avfilter_inout_free(&out);
    nx_enc_close(e);
    return NULL;
}

void nx_enc_size(NxEnc *e, int *w, int *h) { *w = e->cc->width; *h = e->cc->height; }
void nx_enc_set_bitrate(NxEnc *e, int64_t b) {
    e->cc->bit_rate = b;
    e->cc->rc_max_rate = b + b / 4;
    e->cc->rc_buffer_size = (int)FFMIN(b / 4, INT32_MAX);
}

/* 1 = pacote em data/len; 0 = nada agora, chame de novo; <0 = fim ou erro.
 * O ponteiro vale até a próxima chamada. */
int nx_enc_next(NxEnc *e, int force_key, const uint8_t **data, int *len, int *key, int64_t *pts) {
    int r;
    av_packet_unref(e->pkt);
    r = avcodec_receive_packet(e->cc, e->pkt);
    if (r == AVERROR(EAGAIN)) {
        r = av_buffersink_get_frame(e->sink, e->frame);
        AVFrame *f = e->frame;
        if (r == AVERROR(EAGAIN)) {
            /* Tela parada: só recodifica o último quadro se alguém acabou de entrar. */
            if (!force_key || !e->last->buf[0]) return 0;
            f = e->last;
        } else if (r < 0) return r;
        else { av_frame_unref(e->last); av_frame_ref(e->last, e->frame); }
        int64_t now = av_gettime_relative() - e->t0;
        if (now <= e->last_pts) now = e->last_pts + 1;
        e->last_pts = f->pts = now;
        f->pict_type = force_key ? AV_PICTURE_TYPE_I : AV_PICTURE_TYPE_NONE;
        r = avcodec_send_frame(e->cc, f);
        av_frame_unref(e->frame);
        if (r < 0 && r != AVERROR(EAGAIN)) return r;
        r = avcodec_receive_packet(e->cc, e->pkt);
        if (r == AVERROR(EAGAIN)) return 2; /* quadro aceito, pacote ainda não saiu */
    }
    if (r < 0) return r;
    *data = e->pkt->data; *len = e->pkt->size;
    *key = !!(e->pkt->flags & AV_PKT_FLAG_KEY);
    *pts = e->pkt->pts;
    return 1;
}

typedef struct NxDec {
    AVCodecContext *cc;
    AVFrame *frame, *sw;
    AVPacket *pkt;
    struct SwsContext *sws;
    int hw_fmt, sw_w, sw_h, sw_fmt, out_w, out_h;
} NxDec;

static enum AVPixelFormat pick_fmt(AVCodecContext *cc, const enum AVPixelFormat *f) {
    NxDec *d = cc->opaque;
    for (const enum AVPixelFormat *p = f; *p != AV_PIX_FMT_NONE; p++)
        if (*p == d->hw_fmt) return *p;
    for (const enum AVPixelFormat *p = f; *p != AV_PIX_FMT_NONE; p++)
        if (!(av_pix_fmt_desc_get(*p)->flags & AV_PIX_FMT_FLAG_HWACCEL)) return *p;
    return AV_PIX_FMT_NONE;
}

void nx_dec_close(NxDec *d) {
    if (!d) return;
    avcodec_free_context(&d->cc);
    av_frame_free(&d->frame); av_frame_free(&d->sw); av_packet_free(&d->pkt);
    sws_free_context(&d->sws);
    av_free(d);
}

/* Tamanho do vídeo segundo o cabeçalho (SPS) do pacote; 0 se o pacote não traz cabeçalho. */
int nx_probe(int hevc, const uint8_t *data, int len, int *w, int *h) {
    enum AVCodecID id = hevc ? AV_CODEC_ID_HEVC : AV_CODEC_ID_H264;
    AVCodecParserContext *p = av_parser_init(id);
    AVCodecContext *cc = avcodec_alloc_context3(avcodec_find_decoder(id));
    uint8_t *buf = av_mallocz(len + AV_INPUT_BUFFER_PADDING_SIZE), *out; int n;
    *w = *h = 0;
    if (p && cc && buf) {
        memcpy(buf, data, len);
        p->flags |= PARSER_FLAG_COMPLETE_FRAMES;
        av_parser_parse2(p, cc, &out, &n, buf, len, 0, 0, 0);
        *w = p->width > 0 ? p->width : 0; *h = p->height > 0 ? p->height : 0;
    }
    if (p) av_parser_close(p);
    avcodec_free_context(&cc); av_free(buf);
    return *w > 0 && *h > 0;
}

/* w/h/head só importam para o decodificador do Android, que precisa saber o tamanho antes de abrir. */
NxDec *nx_dec_open(const char *codec, int try_hw, int threads, int w, int h, const uint8_t *head, int head_len) {
    const AVCodec *c = avcodec_find_decoder_by_name(codec);
    if (!c) return NULL;
    NxDec *d = av_mallocz(sizeof *d);
    d->hw_fmt = AV_PIX_FMT_NONE;
    d->cc = avcodec_alloc_context3(c);
    d->cc->opaque = d;
    d->cc->flags |= AV_CODEC_FLAG_LOW_DELAY;
    d->cc->thread_type = FF_THREAD_SLICE;
    d->cc->thread_count = threads;
    d->cc->width = w; d->cc->height = h;
    if (head_len > 0) {
        d->cc->extradata = av_mallocz(head_len + AV_INPUT_BUFFER_PADDING_SIZE);
        memcpy(d->cc->extradata, head, head_len);
        d->cc->extradata_size = head_len;
    }
    d->frame = av_frame_alloc(); d->sw = av_frame_alloc(); d->pkt = av_packet_alloc();
#ifdef _WIN32
    if (try_hw) {
        AVBufferRef *dev = NULL;
        if (av_hwdevice_ctx_create(&dev, AV_HWDEVICE_TYPE_D3D11VA, NULL, NULL, 0) >= 0) {
            d->cc->hw_device_ctx = dev;
            d->hw_fmt = AV_PIX_FMT_D3D11;
            d->cc->get_format = pick_fmt;
        }
    }
#else
    (void)try_hw; (void)pick_fmt;
#endif
    if (avcodec_open2(d->cc, c, NULL) < 0) { nx_dec_close(d); return NULL; }
    return d;
}

int nx_dec_send(NxDec *d, const uint8_t *data, int len) {
    int r = av_new_packet(d->pkt, len);
    if (r < 0) return r;
    memcpy(d->pkt->data, data, len);
    r = avcodec_send_packet(d->cc, d->pkt);
    av_packet_unref(d->pkt);
    return r;
}

/* 1 = há quadro; w/h já ajustados para caber em max_w x max_h. */
int nx_dec_frame(NxDec *d, int max_w, int max_h, int *w, int *h) {
    int r = avcodec_receive_frame(d->cc, d->frame);
    if (r == AVERROR(EAGAIN)) return 0;
    if (r < 0) return r;
    AVFrame *f = d->frame;
    if (f->hw_frames_ctx) {
        av_frame_unref(d->sw);
        if ((r = av_hwframe_transfer_data(d->sw, f, 0)) < 0) return r;
        d->sw->colorspace = f->colorspace; d->sw->color_range = f->color_range;
        av_frame_unref(f); av_frame_move_ref(f, d->sw);
    }
    double s = 1;
    if (f->width > max_w) s = (double)max_w / f->width;
    if (f->height * s > max_h) s = (double)max_h / f->height;
    d->out_w = s < 1 ? ((int)(f->width * s)) & ~1 : f->width;
    d->out_h = s < 1 ? ((int)(f->height * s)) & ~1 : f->height;
    *w = d->out_w; *h = d->out_h;
    return 1;
}

int nx_dec_rgba(NxDec *d, uint8_t *dst, int threads) {
    AVFrame *f = d->frame;
    int r;
    if (!d->sws || d->sw_w != f->width || d->sw_h != f->height || d->sw_fmt != f->format) {
        sws_free_context(&d->sws);
        d->sws = sws_alloc_context();
        d->sws->threads = threads;
        d->sws->flags = SWS_FAST_BILINEAR;
        d->sw_w = f->width; d->sw_h = f->height; d->sw_fmt = f->format;
    }
    AVFrame *o = d->sw;
    av_frame_unref(o);
    o->width = d->out_w; o->height = d->out_h; o->format = AV_PIX_FMT_RGBA;
    o->color_range = AVCOL_RANGE_JPEG; o->colorspace = AVCOL_SPC_RGB;
    o->color_primaries = f->color_primaries; o->color_trc = f->color_trc;
    av_image_fill_arrays(o->data, o->linesize, dst, AV_PIX_FMT_RGBA, d->out_w, d->out_h, 1);
    r = sws_scale_frame(d->sws, o, f);
    av_frame_unref(o); av_frame_unref(f);
    return r;
}

void nx_log_level(int level) {
    av_log_set_level(level);
    av_log_set_callback(on_log);
}
