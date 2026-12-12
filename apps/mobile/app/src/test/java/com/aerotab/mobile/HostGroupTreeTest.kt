package com.aerotab.mobile

import com.aerotab.mobile.ui.hosts.HostGroupTree
import com.aerotab.mobile.ui.hosts.HostTreeItem
import org.junit.Assert.assertEquals
import org.junit.Test

class HostGroupTreeTest {
    private val sample = listOf(
        HostTreeItem("1", "db-slave", "Prod", "10.0.1.2", listOf("postgres"), favorite = false),
        HostTreeItem("2", "web-main", "Prod", "10.0.1.1", listOf("nginx"), favorite = true),
        HostTreeItem("3", "bastion", null, "1.2.3.4", listOf("jump"), favorite = false),
        HostTreeItem("4", "devbox", "Dev", "192.168.1.9", listOf("rust"), favorite = false),
    )

    @Test
    fun sortsFavoritesFirstAndGroupsAlphabeticallyWithUngroupedLast() {
        val sections = HostGroupTree.buildSections(sample, "")
        assertEquals(listOf("Prod", "Dev", null), sections.map { it.groupName })
        assertEquals(listOf("web-main", "db-slave"), sections[0].items.map { it.name })
    }

    @Test
    fun filtersByNameHostGroupAndTag() {
        assertEquals(listOf("db-slave"), HostGroupTree.buildSections(sample, "postgres").flatMap { it.items }.map { it.name })
        assertEquals(listOf("bastion"), HostGroupTree.buildSections(sample, "1.2.3").flatMap { it.items }.map { it.name })
        assertEquals(listOf("devbox"), HostGroupTree.buildSections(sample, "dev").flatMap { it.items }.map { it.name })
    }
}
