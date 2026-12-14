package com.littlechrome.browser.vault

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class VaultCsvTest {

    @Test
    fun parsesChromeAndFirefoxCsvWithQuotesAndCommas() {
        val csv = "\uFEFFname,url,username,password,note\r\n" +
            "GitHub,https://github.com/login,alice@example.com,\"p@ss,with\"\"quotes\"\"\",\"Line 1\nLine 2\"\r\n" +
            ",https://open.spotify.com,bob,secret123,\r\n"

        val items = VaultCsv.parseChromePasswordsCsv(csv)
        assertEquals(2, items.size)

        assertEquals("GitHub", items[0].name)
        assertEquals("https://github.com/login", items[0].url)
        assertEquals("alice@example.com", items[0].username)
        assertEquals("p@ss,with\"quotes\"", items[0].password)
        assertEquals("Line 1\nLine 2", items[0].notes)

        assertEquals("open.spotify.com", items[1].name)
        assertEquals("bob", items[1].username)
        assertEquals("secret123", items[1].password)
    }

    @Test
    fun exportsAndReimportsRoundTripCleanly() {
        val sample = listOf(
            VaultItem(
                id = "1",
                name = "Test, Site",
                url = "https://example.org",
                username = "user@test.org",
                password = "a\"b,c",
                notes = "note",
                createdAt = 1L,
                updatedAt = 1L,
            )
        )
        val exported = VaultCsv.exportChromePasswordsCsv(sample)
        assertTrue(exported.startsWith("name,url,username,password,note"))
        val reimported = VaultCsv.parseChromePasswordsCsv(exported)
        assertEquals(1, reimported.size)
        assertEquals("Test, Site", reimported[0].name)
        assertEquals("a\"b,c", reimported[0].password)
    }
}
