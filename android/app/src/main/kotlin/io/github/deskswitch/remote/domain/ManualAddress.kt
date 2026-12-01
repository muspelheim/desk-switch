package io.github.deskswitch.remote.domain

/** Accepts the same DNS, IPv4 and IPv6 entries as the manual connection control. */
internal fun validManualAddress(address: String): Boolean =
    address.isNotEmpty() && address.length <= 253 && address.none(Char::isWhitespace) && '/' !in address
