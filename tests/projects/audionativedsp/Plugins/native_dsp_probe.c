/* Native audio DSP plugin for tests/projects/audionativedsp.
 * Implements Unity's Native Audio Plugin SDK (AudioPluginInterface.h, API 0x010403):
 *   0: ProbeMixerGain        (plain mixer DSP: Gain, Bias, Pan + getfloatbuffer + setposition)
 *   1: ProbeMixerSidechain   (IS_SIDECHAIN_TARGET: Mix, DryGain)
 *   2: ProbeMixerSpatialData (NEEDS_SPATIALIZER_DATA: Scale, records listenermatrix)
 *   3: ProbeMixerNoBuf       (plain mixer DSP without getfloatbuffer)
 *   4: ProbeMultiSpatializer (IS_SPATIALIZER: Gain, Mode + setposition, multi-channel capable)
 *   5: ProbeMultiAmbisonic   (IS_AMBISONIC_DECODER | USE_OUTPUT_CHANNEL_COUNT + setposition)
 *   6: ProbeMixerFixed2Ch    (plain mixer DSP declaring def.channels = 2)
 *   7: ProbeSpatFixed2Ch     (IS_SPATIALIZER declaring def.channels = 2)
 */
#include <math.h>
#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#define UNITY_AUDIO_PLUGIN_API_VERSION 0x010403
#define UNITY_AUDIODSP_OK 0
#define UNITY_AUDIODSP_ERR_UNSUPPORTED 1

#if defined(_WIN32)
#define EXPORT_API __declspec(dllexport)
#else
#define EXPORT_API __attribute__((visibility("default")))
#endif

typedef uint32_t UInt32;
typedef uint64_t UInt64;
typedef int UNITY_AUDIODSP_RESULT;

struct UnityAudioEffectState;

typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_CreateCallback)(struct UnityAudioEffectState* state);
typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_ReleaseCallback)(struct UnityAudioEffectState* state);
typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_ResetCallback)(struct UnityAudioEffectState* state);
typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_ProcessCallback)(struct UnityAudioEffectState* state, float* inbuffer, float* outbuffer, unsigned int length, int inchannels, int outchannels);
typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_SetPositionCallback)(struct UnityAudioEffectState* state, unsigned int pos);
typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_SetFloatParameterCallback)(struct UnityAudioEffectState* state, int index, float value);
typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_GetFloatParameterCallback)(struct UnityAudioEffectState* state, int index, float* value, char* valuestr);
typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_GetFloatBufferCallback)(struct UnityAudioEffectState* state, const char* name, float* buffer, int numsamples);
typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_DistanceAttenuationCallback)(struct UnityAudioEffectState* state, float distanceIn, float attenuationIn, float* attenuationOut);

enum {
    Flag_IsSideChainTarget          = 1 << 0,
    Flag_IsSpatializer              = 1 << 1,
    Flag_IsAmbisonicDecoder         = 1 << 2,
    Flag_AppliesDistanceAttenuation = 1 << 3,
    Flag_NeedsSpatializerData       = 1 << 4,
    Flag_UseOutputChannelCount      = 1 << 5
};

typedef struct UnityAudioSpatializerData {
    float listenermatrix[16];
    float sourcematrix[16];
    float spatialblend;
    float reverbzonemix;
    float spread;
    float stereopan;
    UnityAudioEffect_DistanceAttenuationCallback distanceattenuationcallback;
    float minDistance;
    float maxDistance;
} UnityAudioSpatializerData;

typedef struct UnityAudioAmbisonicData {
    float listenermatrix[16];
    float sourcematrix[16];
    float spatialblend;
    float reverbzonemix;
    float spread;
    float stereopan;
    UnityAudioEffect_DistanceAttenuationCallback distanceattenuationcallback;
    int ambisonicOutChannels;
    float volume;
} UnityAudioAmbisonicData;

typedef struct UnityAudioEffectState {
    union {
        struct {
            UInt32 structsize;
            UInt32 samplerate;
            UInt64 currdsptick;
            UInt64 prevdsptick;
            float* sidechainbuffer;
            void* effectdata;
            UInt32 flags;
            void* internal;
            UnityAudioSpatializerData* spatializerdata;
            UInt32 dspbuffersize;
            UInt32 hostapiversion;
            UnityAudioAmbisonicData* ambisonicdata;
        };
        unsigned char pad[80];
    };
} UnityAudioEffectState;

typedef struct UnityAudioParameterDefinition {
    char name[16];
    char unit[16];
    const char* description;
    float min;
    float max;
    float defaultval;
    float displayscale;
    float displayexponent;
} UnityAudioParameterDefinition;

typedef struct UnityAudioEffectDefinition {
    UInt32 structsize;
    UInt32 paramstructsize;
    UInt32 apiversion;
    UInt32 pluginversion;
    UInt32 channels;
    UInt32 numparameters;
    UInt64 flags;
    char name[32];
    UnityAudioEffect_CreateCallback create;
    UnityAudioEffect_ReleaseCallback release;
    UnityAudioEffect_ResetCallback reset;
    UnityAudioEffect_ProcessCallback process;
    UnityAudioEffect_SetPositionCallback setposition;
    UnityAudioParameterDefinition* paramdefs;
    UnityAudioEffect_SetFloatParameterCallback setfloatparameter;
    UnityAudioEffect_GetFloatParameterCallback getfloatparameter;
    UnityAudioEffect_GetFloatBufferCallback getfloatbuffer;
} UnityAudioEffectDefinition;

#define NUM_KINDS 8
#define MAX_SETPOS_HISTORY 16

typedef struct NativeDspStats {
    int creates;
    int releases;
    int resets;
    int process_calls;
    int set_calls;
    int get_calls;
    int setpos_calls;
    int getbuf_calls;
    uint32_t structsize;
    uint32_t samplerate;
    uint32_t dspbuffersize;
    uint32_t hostapiversion;
    uint32_t state_flags;
    int inchannels;
    int outchannels;
    uint32_t length;
    int has_sidechain;
    int has_spatializerdata;
    int has_ambisonicdata;
    int ambisonic_out_channels;
    uint32_t last_tick_delta;
    float last_param[3];
    float in_mean[8];
    float in_max[8];
    float sc_mean[8];
    float sc_max[8];
    float listenermatrix[16];
    uint32_t setpos_history[MAX_SETPOS_HISTORY];
    int setpos_history_count;
} NativeDspStats;

typedef struct EffectInstance {
    float p[3];
    int kind;
    int num_params;
    int proc_count;
    float last_in_ch0;
    float last_out_ch0;
} EffectInstance;

static pthread_mutex_t g_mutex = PTHREAD_MUTEX_INITIALIZER;
static NativeDspStats g_stats[NUM_KINDS];

static void record_common(NativeDspStats* st, UnityAudioEffectState* state) {
    st->structsize = state->structsize;
    st->samplerate = state->samplerate;
    st->dspbuffersize = state->dspbuffersize;
    st->hostapiversion = state->hostapiversion;
    st->state_flags = state->flags;
    st->has_sidechain = state->sidechainbuffer != NULL ? 1 : 0;
    st->has_spatializerdata = state->spatializerdata != NULL ? 1 : 0;
    st->has_ambisonicdata = state->ambisonicdata != NULL ? 1 : 0;
}

static UNITY_AUDIODSP_RESULT make_instance(UnityAudioEffectState* state, int kind, int num_params, float d0, float d1, float d2) {
    EffectInstance* inst = (EffectInstance*)calloc(1, sizeof(EffectInstance));
    if (!inst) return UNITY_AUDIODSP_ERR_UNSUPPORTED;
    inst->p[0] = d0;
    inst->p[1] = d1;
    inst->p[2] = d2;
    inst->kind = kind;
    inst->num_params = num_params;
    state->effectdata = inst;
    if (kind >= 0 && kind < NUM_KINDS) {
        pthread_mutex_lock(&g_mutex);
        g_stats[kind].creates++;
        record_common(&g_stats[kind], state);
        pthread_mutex_unlock(&g_mutex);
    }
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT gain_create(UnityAudioEffectState* s) { return make_instance(s, 0, 3, 0.5f, 0.0f, 0.0f); }
static UNITY_AUDIODSP_RESULT sc_create(UnityAudioEffectState* s) { return make_instance(s, 1, 2, 1.0f, 1.0f, 0.0f); }
static UNITY_AUDIODSP_RESULT sd_create(UnityAudioEffectState* s) { return make_instance(s, 2, 1, 1.0f, 0.0f, 0.0f); }
static UNITY_AUDIODSP_RESULT nobuf_create(UnityAudioEffectState* s) { return make_instance(s, 3, 1, 1.0f, 0.0f, 0.0f); }
static UNITY_AUDIODSP_RESULT spat_create(UnityAudioEffectState* s) { return make_instance(s, 4, 2, 1.0f, 0.0f, 0.0f); }
static UNITY_AUDIODSP_RESULT ambi_create(UnityAudioEffectState* s) { return make_instance(s, 5, 1, 1.0f, 0.0f, 0.0f); }
static UNITY_AUDIODSP_RESULT fixed2_mixer_create(UnityAudioEffectState* s) { return make_instance(s, 6, 1, 0.5f, 0.0f, 0.0f); }
static UNITY_AUDIODSP_RESULT fixed2_spat_create(UnityAudioEffectState* s) { return make_instance(s, 7, 1, 1.0f, 0.0f, 0.0f); }

static UNITY_AUDIODSP_RESULT common_release(UnityAudioEffectState* state) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    if (inst) {
        int kind = inst->kind;
        if (kind >= 0 && kind < NUM_KINDS) {
            pthread_mutex_lock(&g_mutex);
            g_stats[kind].releases++;
            pthread_mutex_unlock(&g_mutex);
        }
        free(inst);
        state->effectdata = NULL;
    }
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT common_reset(UnityAudioEffectState* state) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    if (inst && inst->kind >= 0 && inst->kind < NUM_KINDS) {
        pthread_mutex_lock(&g_mutex);
        g_stats[inst->kind].resets++;
        pthread_mutex_unlock(&g_mutex);
    }
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT common_set_float(UnityAudioEffectState* state, int index, float value) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    if (!inst || index < 0 || index >= inst->num_params) return UNITY_AUDIODSP_ERR_UNSUPPORTED;
    inst->p[index] = value;
    if (inst->kind >= 0 && inst->kind < NUM_KINDS) {
        pthread_mutex_lock(&g_mutex);
        g_stats[inst->kind].set_calls++;
        g_stats[inst->kind].last_param[index] = value;
        pthread_mutex_unlock(&g_mutex);
    }
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT common_get_float(UnityAudioEffectState* state, int index, float* value, char* valuestr) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    if (!inst || index < 0 || index >= inst->num_params) return UNITY_AUDIODSP_ERR_UNSUPPORTED;
    if (value) *value = inst->p[index];
    if (valuestr) valuestr[0] = '\0';
    if (inst->kind >= 0 && inst->kind < NUM_KINDS) {
        pthread_mutex_lock(&g_mutex);
        g_stats[inst->kind].get_calls++;
        pthread_mutex_unlock(&g_mutex);
    }
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT common_set_position(UnityAudioEffectState* state, unsigned int pos) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    if (inst && inst->kind >= 0 && inst->kind < NUM_KINDS) {
        pthread_mutex_lock(&g_mutex);
        NativeDspStats* st = &g_stats[inst->kind];
        st->setpos_calls++;
        if (st->setpos_history_count < MAX_SETPOS_HISTORY) {
            st->setpos_history[st->setpos_history_count++] = pos;
        }
        pthread_mutex_unlock(&g_mutex);
    }
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT gain_get_float_buffer(UnityAudioEffectState* state, const char* name, float* buffer, int numsamples) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    if (!inst || !name || !buffer || numsamples <= 0) return UNITY_AUDIODSP_ERR_UNSUPPORTED;
    pthread_mutex_lock(&g_mutex);
    g_stats[0].getbuf_calls++;
    float in0 = inst->last_in_ch0;
    float out0 = inst->last_out_ch0;
    float gain = inst->p[0];
    float count = (float)inst->proc_count;
    pthread_mutex_unlock(&g_mutex);

    if (strcmp(name, "Peak") == 0) {
        float vals[4] = { in0, out0, gain, count };
        for (int i = 0; i < numsamples && i < 4; i++) {
            buffer[i] = vals[i];
        }
        return UNITY_AUDIODSP_OK;
    }
    if (strcmp(name, "ErrorNonZero") == 0) {
        float vals[4] = { 1.25f, 2.5f, 3.75f, 5.0f };
        for (int i = 0; i < numsamples && i < 4; i++) {
            buffer[i] = vals[i];
        }
        return UNITY_AUDIODSP_ERR_UNSUPPORTED;
    }
    if (strcmp(name, "NonFinite") == 0) {
        float vals[4] = { NAN, -INFINITY, INFINITY, 0.25f };
        for (int i = 0; i < numsamples && i < 4; i++) {
            buffer[i] = vals[i];
        }
        return UNITY_AUDIODSP_OK;
    }
    return UNITY_AUDIODSP_ERR_UNSUPPORTED;
}

static void measure_buffer_channels(const float* buf, unsigned int length, int channels, float out_mean[8], float out_max[8]) {
    for (int c = 0; c < 8; c++) {
        out_mean[c] = 0.0f;
        out_max[c] = 0.0f;
    }
    if (!buf || length == 0 || channels <= 0) return;
    int lim = channels < 8 ? channels : 8;
    double sums[8] = {0};
    for (unsigned int f = 0; f < length; f++) {
        for (int c = 0; c < lim; c++) {
            float v = buf[f * (unsigned int)channels + (unsigned int)c];
            sums[c] += (double)v;
            float a = fabsf(v);
            if (a > out_max[c]) out_max[c] = a;
        }
    }
    for (int c = 0; c < lim; c++) {
        out_mean[c] = (float)(sums[c] / (double)length);
    }
}

static UNITY_AUDIODSP_RESULT gain_process(UnityAudioEffectState* state, float* inbuf, float* outbuf, unsigned int length, int inchannels, int outchannels) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    float gain = inst ? inst->p[0] : 0.5f;
    float bias = inst ? inst->p[1] : 0.0f;
    float pan  = inst ? inst->p[2] : 0.0f;
    float in_mean[8], in_max[8];
    measure_buffer_channels(inbuf, length, inchannels, in_mean, in_max);

    for (unsigned int f = 0; f < length; f++) {
        for (int c = 0; c < outchannels; c++) {
            float s = (inchannels > 0) ? inbuf[f * (unsigned int)inchannels + (unsigned int)(c < inchannels ? c : 0)] : 0.0f;
            float pm = 1.0f;
            if (outchannels >= 2) {
                if (c == 0) pm = 1.0f - pan * 0.25f;
                else if (c == 1) pm = 1.0f + pan * 0.25f;
            }
            outbuf[f * (unsigned int)outchannels + (unsigned int)c] = s * gain * pm + bias;
        }
    }

    float out0_mean = 0.0f;
    if (length > 0 && outchannels > 0) {
        double s0 = 0.0;
        for (unsigned int f = 0; f < length; f++) s0 += (double)outbuf[f * (unsigned int)outchannels];
        out0_mean = (float)(s0 / (double)length);
    }

    pthread_mutex_lock(&g_mutex);
    if (inst) {
        inst->proc_count++;
        inst->last_in_ch0 = in_mean[0];
        inst->last_out_ch0 = out0_mean;
    }
    NativeDspStats* st = &g_stats[0];
    st->process_calls++;
    record_common(st, state);
    st->inchannels = inchannels;
    st->outchannels = outchannels;
    st->length = length;
    st->last_tick_delta = (uint32_t)(state->currdsptick - state->prevdsptick);
    int any_in = 0;
    for (int c = 0; c < 8; c++) {
        if (in_max[c] > 1e-6f) { any_in = 1; break; }
    }
    if (any_in) {
        memcpy(st->in_mean, in_mean, sizeof(in_mean));
        memcpy(st->in_max, in_max, sizeof(in_max));
    }
    pthread_mutex_unlock(&g_mutex);
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT sc_process(UnityAudioEffectState* state, float* inbuf, float* outbuf, unsigned int length, int inchannels, int outchannels) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    float mix = inst ? inst->p[0] : 1.0f;
    float dry = inst ? inst->p[1] : 1.0f;
    float in_mean[8], in_max[8], sc_mean[8], sc_max[8];
    measure_buffer_channels(inbuf, length, inchannels, in_mean, in_max);
    measure_buffer_channels(state->sidechainbuffer, length, inchannels, sc_mean, sc_max);

    for (unsigned int f = 0; f < length; f++) {
        for (int c = 0; c < outchannels; c++) {
            unsigned int in_idx = f * (unsigned int)inchannels + (unsigned int)(c < inchannels ? c : 0);
            float s = (inchannels > 0) ? inbuf[in_idx] : 0.0f;
            float sc = (state->sidechainbuffer != NULL && inchannels > 0) ? state->sidechainbuffer[in_idx] : 0.0f;
            outbuf[f * (unsigned int)outchannels + (unsigned int)c] = s * dry + sc * mix;
        }
    }

    pthread_mutex_lock(&g_mutex);
    NativeDspStats* st = &g_stats[1];
    st->process_calls++;
    record_common(st, state);
    st->inchannels = inchannels;
    st->outchannels = outchannels;
    st->length = length;
    st->last_tick_delta = (uint32_t)(state->currdsptick - state->prevdsptick);
    memcpy(st->in_mean, in_mean, sizeof(in_mean));
    memcpy(st->in_max, in_max, sizeof(in_max));
    memcpy(st->sc_mean, sc_mean, sizeof(sc_mean));
    memcpy(st->sc_max, sc_max, sizeof(sc_max));
    pthread_mutex_unlock(&g_mutex);
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT sd_process(UnityAudioEffectState* state, float* inbuf, float* outbuf, unsigned int length, int inchannels, int outchannels) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    float scale = inst ? inst->p[0] : 1.0f;
    for (unsigned int f = 0; f < length; f++) {
        for (int c = 0; c < outchannels; c++) {
            float s = (inchannels > 0) ? inbuf[f * (unsigned int)inchannels + (unsigned int)(c < inchannels ? c : 0)] : 0.0f;
            outbuf[f * (unsigned int)outchannels + (unsigned int)c] = s * scale;
        }
    }
    pthread_mutex_lock(&g_mutex);
    NativeDspStats* st = &g_stats[2];
    st->process_calls++;
    record_common(st, state);
    st->inchannels = inchannels;
    st->outchannels = outchannels;
    st->length = length;
    if (state->spatializerdata != NULL) {
        memcpy(st->listenermatrix, state->spatializerdata->listenermatrix, sizeof(float) * 16);
    }
    pthread_mutex_unlock(&g_mutex);
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT nobuf_process(UnityAudioEffectState* state, float* inbuf, float* outbuf, unsigned int length, int inchannels, int outchannels) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    float gain = inst ? inst->p[0] : 1.0f;
    for (unsigned int f = 0; f < length; f++) {
        for (int c = 0; c < outchannels; c++) {
            float s = (inchannels > 0) ? inbuf[f * (unsigned int)inchannels + (unsigned int)(c < inchannels ? c : 0)] : 0.0f;
            outbuf[f * (unsigned int)outchannels + (unsigned int)c] = s * gain;
        }
    }
    pthread_mutex_lock(&g_mutex);
    g_stats[3].process_calls++;
    record_common(&g_stats[3], state);
    g_stats[3].inchannels = inchannels;
    g_stats[3].outchannels = outchannels;
    g_stats[3].length = length;
    pthread_mutex_unlock(&g_mutex);
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT spat_process(UnityAudioEffectState* state, float* inbuf, float* outbuf, unsigned int length, int inchannels, int outchannels) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    float gain = inst ? inst->p[0] : 1.0f;
    float mode = inst ? inst->p[1] : 0.0f;
    float in_mean[8], in_max[8];
    measure_buffer_channels(inbuf, length, inchannels, in_mean, in_max);

    for (unsigned int f = 0; f < length; f++) {
        if (mode >= 0.5f) {
            float sum = 0.0f;
            for (int k = 0; k < inchannels; k++) {
                sum += inbuf[f * (unsigned int)inchannels + (unsigned int)k];
            }
            for (int c = 0; c < outchannels; c++) {
                outbuf[f * (unsigned int)outchannels + (unsigned int)c] = sum * gain * (0.1f * (float)(c + 1));
            }
        } else {
            for (int c = 0; c < outchannels; c++) {
                float s = (inchannels > 0 && c < inchannels) ? inbuf[f * (unsigned int)inchannels + (unsigned int)c] : 0.0f;
                outbuf[f * (unsigned int)outchannels + (unsigned int)c] = s * gain;
            }
        }
    }

    pthread_mutex_lock(&g_mutex);
    NativeDspStats* st = &g_stats[4];
    st->process_calls++;
    record_common(st, state);
    st->inchannels = inchannels;
    st->outchannels = outchannels;
    st->length = length;
    memcpy(st->in_mean, in_mean, sizeof(in_mean));
    memcpy(st->in_max, in_max, sizeof(in_max));
    if (state->spatializerdata != NULL) {
        memcpy(st->listenermatrix, state->spatializerdata->listenermatrix, sizeof(float) * 16);
    }
    pthread_mutex_unlock(&g_mutex);
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT ambi_process(UnityAudioEffectState* state, float* inbuf, float* outbuf, unsigned int length, int inchannels, int outchannels) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    float gain = inst ? inst->p[0] : 1.0f;
    float in_mean[8], in_max[8];
    measure_buffer_channels(inbuf, length, inchannels, in_mean, in_max);

    int target_ch = outchannels;
    if (state->ambisonicdata != NULL && state->ambisonicdata->ambisonicOutChannels > 0 && state->ambisonicdata->ambisonicOutChannels < target_ch) {
        target_ch = state->ambisonicdata->ambisonicOutChannels;
    }
    for (unsigned int f = 0; f < length; f++) {
        for (int c = 0; c < outchannels; c++) {
            float v = 0.0f;
            if (c < target_ch && inchannels > 0) {
                v = inbuf[f * (unsigned int)inchannels + (unsigned int)(c % inchannels)] * gain;
            }
            outbuf[f * (unsigned int)outchannels + (unsigned int)c] = v;
        }
    }

    pthread_mutex_lock(&g_mutex);
    NativeDspStats* st = &g_stats[5];
    st->process_calls++;
    record_common(st, state);
    st->inchannels = inchannels;
    st->outchannels = outchannels;
    st->length = length;
    st->ambisonic_out_channels = state->ambisonicdata ? state->ambisonicdata->ambisonicOutChannels : 0;
    memcpy(st->in_mean, in_mean, sizeof(in_mean));
    memcpy(st->in_max, in_max, sizeof(in_max));
    pthread_mutex_unlock(&g_mutex);
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT fixed2_process_common(UnityAudioEffectState* state, float* inbuf, float* outbuf, unsigned int length, int inchannels, int outchannels, int kind) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    float gain = inst ? inst->p[0] : 1.0f;
    float in_mean[8], in_max[8];
    measure_buffer_channels(inbuf, length, inchannels, in_mean, in_max);

    for (unsigned int f = 0; f < length; f++) {
        for (int c = 0; c < outchannels; c++) {
            float s = (c < inchannels) ? inbuf[f * (unsigned int)inchannels + (unsigned int)c] : 0.0f;
            outbuf[f * (unsigned int)outchannels + (unsigned int)c] = s * gain;
        }
    }

    pthread_mutex_lock(&g_mutex);
    NativeDspStats* st = &g_stats[kind];
    st->process_calls++;
    record_common(st, state);
    st->inchannels = inchannels;
    st->outchannels = outchannels;
    st->length = length;
    memcpy(st->in_mean, in_mean, sizeof(in_mean));
    memcpy(st->in_max, in_max, sizeof(in_max));
    pthread_mutex_unlock(&g_mutex);
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT fixed2_mixer_process(UnityAudioEffectState* s, float* i, float* o, unsigned int l, int ic, int oc) {
    return fixed2_process_common(s, i, o, l, ic, oc, 6);
}

static UNITY_AUDIODSP_RESULT fixed2_spat_process(UnityAudioEffectState* s, float* i, float* o, unsigned int l, int ic, int oc) {
    return fixed2_process_common(s, i, o, l, ic, oc, 7);
}

static UnityAudioParameterDefinition g_gain_params[3] = {
    { "Gain", "", "Linear gain", 0.0f, 4.0f, 0.5f, 1.0f, 1.0f },
    { "Bias", "", "DC bias", -1.0f, 1.0f, 0.0f, 1.0f, 1.0f },
    { "Pan",  "", "Stereo tilt", -1.0f, 1.0f, 0.0f, 1.0f, 1.0f },
};
static UnityAudioParameterDefinition g_sc_params[2] = {
    { "Mix",     "", "Sidechain mix", 0.0f, 2.0f, 1.0f, 1.0f, 1.0f },
    { "DryGain", "", "Dry gain",      0.0f, 2.0f, 1.0f, 1.0f, 1.0f },
};
static UnityAudioParameterDefinition g_sd_params[1] = {
    { "Scale", "", "Output scale", 0.0f, 2.0f, 1.0f, 1.0f, 1.0f },
};
static UnityAudioParameterDefinition g_nobuf_params[1] = {
    { "Gain", "", "Output gain", 0.0f, 2.0f, 1.0f, 1.0f, 1.0f },
};
static UnityAudioParameterDefinition g_spat_params[2] = {
    { "Gain", "", "Spatializer gain", 0.0f, 2.0f, 1.0f, 1.0f, 1.0f },
    { "Mode", "", "Routing mode",     0.0f, 2.0f, 0.0f, 1.0f, 1.0f },
};
static UnityAudioParameterDefinition g_ambi_params[1] = {
    { "Gain", "", "Ambisonic gain", 0.0f, 2.0f, 1.0f, 1.0f, 1.0f },
};
static UnityAudioParameterDefinition g_fixed2_mixer_params[1] = {
    { "Gain", "", "Fixed2 mixer gain", 0.0f, 2.0f, 0.5f, 1.0f, 1.0f },
};
static UnityAudioParameterDefinition g_fixed2_spat_params[1] = {
    { "Gain", "", "Fixed2 spat gain", 0.0f, 2.0f, 1.0f, 1.0f, 1.0f },
};

static UnityAudioEffectDefinition g_defs[NUM_KINDS];
static UnityAudioEffectDefinition* g_def_ptrs[NUM_KINDS];

static void init_def(
    UnityAudioEffectDefinition* d,
    const char* name,
    UInt64 flags,
    UInt32 num_params,
    UnityAudioParameterDefinition* params,
    UnityAudioEffect_CreateCallback create,
    UnityAudioEffect_ProcessCallback process,
    UnityAudioEffect_SetPositionCallback setpos,
    UnityAudioEffect_GetFloatBufferCallback getbuf)
{
    memset(d, 0, sizeof(*d));
    d->structsize = (UInt32)sizeof(UnityAudioEffectDefinition);
    d->paramstructsize = (UInt32)sizeof(UnityAudioParameterDefinition);
    d->apiversion = UNITY_AUDIO_PLUGIN_API_VERSION;
    d->pluginversion = 0x010000;
    d->channels = 0;
    d->numparameters = num_params;
    d->flags = flags;
    strncpy(d->name, name, sizeof(d->name) - 1);
    d->create = create;
    d->release = common_release;
    d->reset = common_reset;
    d->process = process;
    d->setposition = setpos;
    d->paramdefs = params;
    d->setfloatparameter = common_set_float;
    d->getfloatparameter = common_get_float;
    d->getfloatbuffer = getbuf;
}

EXPORT_API int UnityGetAudioEffectDefinitions(UnityAudioEffectDefinition*** definitionptr) {
    init_def(&g_defs[0], "ProbeMixerGain", 0, 3, g_gain_params, gain_create, gain_process, common_set_position, gain_get_float_buffer);
    init_def(&g_defs[1], "ProbeMixerSidechain", Flag_IsSideChainTarget, 2, g_sc_params, sc_create, sc_process, NULL, NULL);
    init_def(&g_defs[2], "ProbeMixerSpatialData", Flag_NeedsSpatializerData, 1, g_sd_params, sd_create, sd_process, NULL, NULL);
    init_def(&g_defs[3], "ProbeMixerNoBuf", 0, 1, g_nobuf_params, nobuf_create, nobuf_process, NULL, NULL);
    init_def(&g_defs[4], "ProbeMultiSpatializer", Flag_IsSpatializer, 2, g_spat_params, spat_create, spat_process, common_set_position, NULL);
    init_def(&g_defs[5], "ProbeMultiAmbisonic", Flag_IsAmbisonicDecoder | Flag_UseOutputChannelCount, 1, g_ambi_params, ambi_create, ambi_process, common_set_position, NULL);
    init_def(&g_defs[6], "ProbeMixerFixed2Ch", 0, 1, g_fixed2_mixer_params, fixed2_mixer_create, fixed2_mixer_process, NULL, NULL);
    g_defs[6].channels = 2;
    init_def(&g_defs[7], "ProbeSpatFixed2Ch", Flag_IsSpatializer, 1, g_fixed2_spat_params, fixed2_spat_create, fixed2_spat_process, NULL, NULL);
    g_defs[7].channels = 2;
    for (int i = 0; i < NUM_KINDS; i++) {
        g_def_ptrs[i] = &g_defs[i];
    }
    *definitionptr = g_def_ptrs;
    return NUM_KINDS;
}

EXPORT_API void ndsp_reset_stats(int kind) {
    if (kind < 0 || kind >= NUM_KINDS) return;
    pthread_mutex_lock(&g_mutex);
    memset(&g_stats[kind], 0, sizeof(NativeDspStats));
    pthread_mutex_unlock(&g_mutex);
}

EXPORT_API void ndsp_get_stats(int kind, NativeDspStats* out) {
    if (kind < 0 || kind >= NUM_KINDS || !out) return;
    pthread_mutex_lock(&g_mutex);
    *out = g_stats[kind];
    pthread_mutex_unlock(&g_mutex);
}
