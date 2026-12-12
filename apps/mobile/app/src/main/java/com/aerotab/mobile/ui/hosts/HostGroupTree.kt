package com.aerotab.mobile.ui.hosts

import uniffi.aerotab_mobile_ffi.ProfileSummary

data class HostTreeItem(
    val id: String,
    val name: String,
    val group: String?,
    val host: String,
    val tags: List<String>,
    val favorite: Boolean,
)

data class HostGroupSection(
    val groupName: String?,
    val items: List<HostTreeItem>,
)

fun ProfileSummary.toTreeItem(): HostTreeItem = HostTreeItem(
    id = id,
    name = name,
    group = group,
    host = host,
    tags = tags,
    favorite = favorite,
)

/**
 * Pure Kotlin host grouping, search filtering, and favorite-first sorting,
 * decoupled from UniFFI for fast JVM unit testing.
 */
object HostGroupTree {
    fun buildSections(items: List<HostTreeItem>, query: String): List<HostGroupSection> {
        val q = query.trim().lowercase()
        val filtered = if (q.isEmpty()) {
            items
        } else {
            items.filter { item ->
                item.name.lowercase().contains(q) ||
                    item.host.lowercase().contains(q) ||
                    (item.group?.lowercase()?.contains(q) == true) ||
                    item.tags.any { it.lowercase().contains(q) }
            }
        }

        val sorted = filtered.sortedWith(
            compareByDescending<HostTreeItem> { it.favorite }
                .thenBy { it.group?.lowercase().orEmpty() }
                .thenBy { it.name.lowercase() },
        )

        val grouped = linkedMapOf<String?, MutableList<HostTreeItem>>()
        // Favorites appear first in ungrouped/named groups cleanly; group keys remain alphabetical except Ungrouped last.
        val groupKeys = sorted
            .map { it.group?.trim()?.takeIf { g -> g.isNotEmpty() } }
            .distinct()
            .sortedWith(compareBy<String?> { it == null }.thenBy { it?.lowercase() })

        for (gk in groupKeys) {
            grouped[gk] = mutableListOf()
        }
        for (item in sorted) {
            val gk = item.group?.trim()?.takeIf { it.isNotEmpty() }
            grouped.getOrPut(gk) { mutableListOf() }.add(item)
        }
        return grouped.entries.map { (k, v) -> HostGroupSection(groupName = k, items = v) }
    }
}
