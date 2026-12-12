package com.littlechrome.browser

import com.littlechrome.browser.vault.VaultCrypto
import com.littlechrome.browser.vault.VaultData
import com.littlechrome.browser.vault.VaultItem
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class VaultCryptoTest {

    @Test
    fun deriveKeysIsDeterministicAndEmailCaseInsensitive() {
        val k1 = VaultCrypto.deriveKeys("User@Example.COM ", "SuperSecret123!")
        val k2 = VaultCrypto.deriveKeys("user@example.com", "SuperSecret123!")
        val k3 = VaultCrypto.deriveKeys("user@example.com", "DifferentPass!")

        assertEquals(k1.authHash, k2.authHash)
        assertTrue(k1.encryptionKey.encoded.contentEquals(k2.encryptionKey.encoded))
        assertNotEquals(k1.authHash, k3.authHash)
    }

    @Test
    fun encryptAndDecryptVaultRoundTrip() {
        val keys = VaultCrypto.deriveKeys("alice@littlechrome.app", "MasterPass#2026")
        val original = VaultData(
            schema = 1,
            items = listOf(
                VaultItem(
                    id = "item-1",
                    name = "Spotify",
                    url = "https://open.spotify.com",
                    username = "alice@example.com",
                    password = "s3cr3t-password",
                    notes = "Premium",
                    createdAt = 1000L,
                    updatedAt = 2000L,
                )
            ),
            neverSave = listOf("bank.example.com"),
        )

        val encrypted = VaultCrypto.encryptVault(keys.encryptionKey, original)
        val decrypted = VaultCrypto.decryptVault(keys.encryptionKey, encrypted.iv, encrypted.ciphertext)

        assertEquals(1, decrypted.items.size)
        assertEquals("Spotify", decrypted.items[0].name)
        assertEquals("s3cr3t-password", decrypted.items[0].password)
        assertEquals(listOf("bank.example.com"), decrypted.neverSave)

        // Wrong key must fail AES-GCM authentication tag check
        val wrong = VaultCrypto.deriveKeys("alice@littlechrome.app", "WrongPassword")
        try {
            VaultCrypto.decryptVault(wrong.encryptionKey, encrypted.iv, encrypted.ciphertext)
            fail("Expected decryption with wrong key to throw")
        } catch (_: Exception) {
            // expected
        }
    }

    @Test
    fun mergeVaultsKeepsNewestUpdate() {
        val older = VaultItem(id = "a", name = "Old", updatedAt = 100L)
        val newer = VaultItem(id = "a", name = "New", updatedAt = 200L)
        val remoteOnly = VaultItem(id = "b", name = "Remote", updatedAt = 150L)

        val merged = VaultCrypto.mergeVaults(
            localVault = VaultData(items = listOf(newer), neverSave = listOf("a.com")),
            remoteVault = VaultData(items = listOf(older, remoteOnly), neverSave = listOf("b.com")),
        )

        assertEquals(2, merged.items.size)
        assertEquals("New", merged.items.first { it.id == "a" }.name)
        assertEquals(setOf("a.com", "b.com"), merged.neverSave.toSet())
    }

    @Test
    fun passwordGeneratorProducesStrongPasswords() {
        val pwd = VaultCrypto.generatePassword(length = 20)
        assertEquals(20, pwd.length)
        assertEquals("strong", VaultCrypto.evaluateStrength(pwd).level)
    }
}
