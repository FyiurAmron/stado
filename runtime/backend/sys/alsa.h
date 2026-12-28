/* ALSA PCM runs independently of the guest's interrupt mask. Only the
   worker writes samples; reset and pause synchronize at chunk boundaries. */
#include <alsa/asoundlib.h>
#include <pthread.h>

static snd_pcm_t *pcm;
static pthread_t worker;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t wake = PTHREAD_COND_INITIALIZER;
static unsigned length, offset, frequency;
static int paused, muted, stopping;
static uint8_t samples[65536];

static void *playback(void *unused)
{
    (void)unused;
    uint8_t silence[1024];
    memset(silence, 128, sizeof silence);
    pthread_mutex_lock(&lock);
    while (!stopping) {
        if (!length || paused) {
            pthread_cond_wait(&wake, &lock);
            continue;
        }
        int rc;
        if (offset < length) {
            unsigned n = length - offset;
            if (n > sizeof silence)
                n = sizeof silence;
            rc = snd_pcm_writei(pcm, muted ? silence : samples + offset, n);
            if (rc > 0) {
                offset += rc;
                continue;
            }
            if (rc == -EPIPE && snd_pcm_prepare(pcm) >= 0)
                rc = -EAGAIN;
        } else {
            /* Nonblocking drain reports EAGAIN until the final frame. */
            rc = snd_pcm_drain(pcm);
            if (!rc) {
                length = 0;
                continue;
            }
        }
        if (rc < 0 && rc != -EAGAIN && rc != -EINTR) {
            fprintf(stderr, "stado: ALSA playback: %s\n", snd_strerror(rc));
            snd_pcm_drop(pcm);
            length = 0;
            continue;
        }
        pthread_mutex_unlock(&lock);
        nanosleep(&(struct timespec){.tv_nsec = 1000000}, NULL);
        pthread_mutex_lock(&lock);
    }
    pthread_mutex_unlock(&lock);
    return NULL;
}

static void close_pcm(void)
{
    pthread_mutex_lock(&lock);
    stopping = 1;
    pthread_cond_signal(&wake);
    pthread_mutex_unlock(&lock);
    pthread_join(worker, NULL);
    snd_pcm_drop(pcm);
    snd_pcm_close(pcm);
}

static int configure(unsigned rate)
{
    int rc = snd_pcm_set_params(pcm, SND_PCM_FORMAT_U8, SND_PCM_ACCESS_RW_INTERLEAVED,
                                1, rate, 1, 50000);
    frequency = rc < 0 ? 0 : rate;
    return rc;
}

int backend_audio(void)
{
    static int tried;
    if (!tried) {
        tried = 1;
        const char *name = getenv("STADO_PCM");
        if (!name)
            name = "default";
        snd_pcm_t *device;
        if (*name && strcmp(name, "off") &&
            snd_pcm_open(&device, name, SND_PCM_STREAM_PLAYBACK, SND_PCM_NONBLOCK) >= 0) {
            pcm = device;
            if (configure(8000) < 0 || pthread_create(&worker, NULL, playback, NULL)) {
                snd_pcm_close(pcm);
                pcm = NULL;
            } else {
                atexit(close_pcm);
            }
        }
    }
    return pcm ? AUDIO_PCM : 0;
}

void backend_pcm(const uint8_t *data, unsigned size, unsigned rate)
{
    if (!pcm || size > sizeof samples)
        return;
    pthread_mutex_lock(&lock);
    snd_pcm_drop(pcm);
    length = offset = 0;
    if (size) {
        int rc = frequency == rate ? snd_pcm_prepare(pcm) : configure(rate);
        if (rc < 0) {
            fprintf(stderr, "stado: ALSA %u Hz: %s\n", rate, snd_strerror(rc));
        } else {
            memcpy(samples, data, size);
            length = size;
            pthread_cond_signal(&wake);
        }
    }
    pthread_mutex_unlock(&lock);
}

int backend_pcm_done(void)
{
    pthread_mutex_lock(&lock);
    int done = !length;
    pthread_mutex_unlock(&lock);
    return done;
}

void backend_pcm_control(int pause, int mute)
{
    if (!pcm)
        return;
    pthread_mutex_lock(&lock);
    if (length && !paused && (pause || muted != mute)) {
        snd_pcm_sframes_t queued;
        if (!snd_pcm_delay(pcm, &queued) && queued > 0)
            offset -= (unsigned long)queued > offset ? offset : (unsigned)queued;
        snd_pcm_drop(pcm);
        if (offset == length || snd_pcm_prepare(pcm) < 0)
            length = 0;
    }
    paused = pause;
    muted = mute;
    pthread_cond_signal(&wake);
    pthread_mutex_unlock(&lock);
}
