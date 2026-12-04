package io.github.deskswitch.remote.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SplashTimelineTest {
    private val frame = 16_666_667L

    private fun settled(): Pair<SplashTimeline.Playback, Long> {
        val playback = SplashTimeline.Playback(frame, 1f)
        var now = 1_000_000_000L
        while (!playback.onFrame(now)) now += frame
        return playback to now
    }

    @Test
    fun waitsForSteadyFramesBeforeTheIntroStarts() {
        val playback = SplashTimeline.Playback(frame, 1f)
        var now = 0L
        repeat(SplashTimeline.Playback.STEADY_FRAMES) {
            assertFalse(playback.onFrame(now))
            now += frame
        }
        assertTrue(playback.onFrame(now))
        assertEquals(0f, playback.millis, 0.001f)
    }

    @Test
    fun aLatePaintDoesNotExtendTheIntro() {
        val (playback, start) = settled()
        var now = start
        // A stall moves the intro on by at most two frames instead of jumping over a beat.
        now += 400_000_000L
        playback.onFrame(now)
        assertEquals(2 * frame / 1_000_000f, playback.millis, 0.01f)
        // Intro time never falls more than half the plan behind the wall clock.
        while (!playback.done(now)) {
            now += 200_000_000L
            playback.onFrame(now)
        }
        assertTrue((now - start) / 1_000_000f <= SplashTimeline.END * 1.5f + 200f)
    }

    @Test
    fun theRemoteStaysHiddenUntilTheIris() {
        for (t in floatArrayOf(0f, 800f, SplashTimeline.OPEN_START)) {
            assertEquals(0f, SplashTimeline.open(t, 0f), 0f)
            assertEquals(1f - SplashTimeline.CONTENT_DEPTH, SplashTimeline.contentScale(t, 0f), 0.0001f)
        }
        assertEquals(1f, SplashTimeline.open(SplashTimeline.END, 0f), 0f)
        assertEquals(1f, SplashTimeline.contentScale(SplashTimeline.END, 0f), 0f)
    }

    @Test
    fun skipRunsTheEndingOnTheWallClock() {
        val (playback, start) = settled()
        playback.onFrame(start + frame)
        assertFalse(playback.ending)
        playback.skip(start + frame)
        assertTrue(playback.ending)
        val half = start + frame + (SplashTimeline.SKIP / 2 * 1_000_000L).toLong()
        assertEquals(0.5f, playback.skipped(half), 0.01f)
        assertFalse(playback.done(half))
        assertTrue(playback.done(start + frame + (SplashTimeline.SKIP * 1_000_000L).toLong()))
    }

    @Test
    fun theChargePeaksAfterTheClickAndFades() {
        assertEquals(0f, SplashTimeline.charge(SplashTimeline.CHARGE_START), 0f)
        assertEquals(1f, SplashTimeline.charge(SplashTimeline.CHARGE_FULL), 0.001f)
        assertEquals(0f, SplashTimeline.charge(SplashTimeline.CHARGE_END), 0.001f)
        assertEquals(1f, SplashTimeline.travel(SplashTimeline.GLIDE_END), 0f)
    }
}
