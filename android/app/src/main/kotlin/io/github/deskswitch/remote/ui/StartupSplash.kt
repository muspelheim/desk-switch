package io.github.deskswitch.remote.ui

import android.animation.Animator
import android.animation.AnimatorListenerAdapter
import android.animation.ValueAnimator
import android.app.Activity
import android.os.Build
import android.view.View
import android.view.ViewGroup
import android.view.animation.LinearInterpolator

/** Reveals the existing Activity content through a finite launch animation. */
internal object StartupSplash {
    private const val DURATION_MS = 970L
    private const val SYSTEM_HANDOFF_FALLBACK_MS = 180L

    fun attach(activity: Activity, root: View, preview: Boolean = false) {
        if (!preview && !ValueAnimator.areAnimatorsEnabled()) return
        val container = root.parent as? ViewGroup ?: return
        val mark = SplashArtwork(root.context)
        val fill = ViewGroup.LayoutParams.MATCH_PARENT
        container.addView(mark, ViewGroup.LayoutParams(fill, fill))
        if (preview) {
            mark.fraction = 0.72f
            return
        }

        val animator = ValueAnimator.ofFloat(0f, 1f).apply {
            duration = DURATION_MS
            interpolator = LinearInterpolator()
            addUpdateListener { mark.fraction = it.animatedValue as Float }
        }
        var started = false
        var finished = false
        val start = Runnable {
            if (mark.isAttachedToWindow && !started && !finished) {
                started = true
                animator.start()
            }
        }
        fun dismiss() {
            if (finished) return
            finished = true
            mark.removeCallbacks(start)
            animator.cancel()
            if (mark.parent === container) container.removeView(mark)
        }
        animator.addListener(object : AnimatorListenerAdapter() {
            override fun onAnimationEnd(animation: Animator) = dismiss()
        })
        mark.setOnClickListener { dismiss() }
        mark.addOnAttachStateChangeListener(object : View.OnAttachStateChangeListener {
            override fun onViewAttachedToWindow(view: View) = Unit

            override fun onViewDetachedFromWindow(view: View) {
                finished = true
                mark.removeCallbacks(start)
                animator.cancel()
            }
        })

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            activity.splashScreen.setOnExitAnimationListener { splash ->
                splash.remove()
                start.run()
            }
            mark.postDelayed(start, SYSTEM_HANDOFF_FALLBACK_MS)
        } else {
            mark.post(start)
        }
    }
}
