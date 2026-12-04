/* Builds against include/salt.h and the C library, plays a song into a buffer.
 *   cargo build --release --no-default-features
 *   cc examples/c_smoke.c -Iinclude -Ltarget/release -lsalt -o target/c_smoke && target/c_smoke */
#include "salt.h"
#include <stdio.h>
#include <math.h>
#include <unistd.h>

int main(void) {
    if (salt_music_new(1000000) != NULL) {
        fprintf(stderr, "a rate out of range should give NULL\n");
        return 1;
    }
    SaltMusic *music = salt_music_new(48000);
    const char *song =
        "bpm 100\n"
        "section explore\n"
        "  piano q1 q3 q5 q8 |\n"
        "  strings layer 1 w1 & 3 & 5 |\n"
        "end_section\n"
        "section duel\n"
        "  square e8 e8 e5 e5 q8 q_ |\n"
        "  kick \"x.x.\"\n"
        "end_section\n"
        "play explore\n";
    if (salt_music_load(music, "school", song, NULL, 0) != 0) {
        fprintf(stderr, "%s\n", salt_music_last_error(music));
        return 1;
    }
    int ready;
    while ((ready = salt_music_is_ready(music, "school")) == 0) usleep(1000);
    if (ready < 0) {
        fprintf(stderr, "%s\n", salt_music_last_error(music));
        return 1;
    }
    salt_music_play(music, "school");
    salt_music_set_intensity(music, 1.0f, 1.0f);

    static float buffer[512 * 2];
    double energy = 0;
    for (int block = 0; block < 48000 * 3 / 512; block++) {
        if (block == 200) salt_music_go_to(music, "duel", SALT_NEXT_BAR, 0);
        salt_music_fill(music, buffer, 512, 2);
        for (int i = 0; i < 512 * 2; i++) energy += buffer[i] * buffer[i];
    }
    printf("status: %s, rms %.3f\n", salt_music_status(music), sqrt(energy / (48000 * 3 * 2)));
    if (salt_music_go_to(music, "boss", SALT_NOW, 0) != 0) printf("expected error: %s\n", salt_music_last_error(music));
    salt_music_free(music);
    return 0;
}
