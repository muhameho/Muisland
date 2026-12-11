using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Runtime.InteropServices;
using System.Security;
using System.Security.Cryptography;
using System.Text;

// Used by transfer-accounts.ps1 on Windows PowerShell 5.1 and PowerShell 7.
public static class MuislandTransfer
{
    public const int Limit = 256 * 1024 * 1024;
    private static readonly byte[] Magic = Encoding.ASCII.GetBytes("MUISLAND-TRANSFER-1\n");
    private const int Iterations = 600000;

    [StructLayout(LayoutKind.Sequential)]
    private struct Blob { public int Length; public IntPtr Data; }
    [DllImport("crypt32.dll", SetLastError = true)]
    private static extern bool CryptProtectData(ref Blob input, IntPtr description, IntPtr entropy,
        IntPtr reserved, IntPtr prompt, int flags, out Blob output);
    [DllImport("crypt32.dll", SetLastError = true)]
    private static extern bool CryptUnprotectData(ref Blob input, IntPtr description, IntPtr entropy,
        IntPtr reserved, IntPtr prompt, int flags, out Blob output);
    [DllImport("kernel32.dll")]
    private static extern IntPtr LocalFree(IntPtr memory);

    private static byte[] Dpapi(byte[] bytes, bool encrypt)
    {
        var handle = GCHandle.Alloc(bytes, GCHandleType.Pinned);
        Blob input = new Blob { Length = bytes.Length, Data = handle.AddrOfPinnedObject() };
        Blob output = new Blob();
        try
        {
            bool ok = encrypt
                ? CryptProtectData(ref input, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, 1, out output)
                : CryptUnprotectData(ref input, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, 1, out output);
            if (!ok) throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
            byte[] result = new byte[output.Length];
            Marshal.Copy(output.Data, result, 0, result.Length);
            return result;
        }
        finally
        {
            handle.Free();
            if (output.Data != IntPtr.Zero)
            {
                for (int i = 0; i < output.Length; i++) Marshal.WriteByte(output.Data, i, 0);
                LocalFree(output.Data);
            }
        }
    }

    public static byte[] Protect(byte[] bytes) { return Dpapi(bytes, true); }
    public static byte[] Unprotect(byte[] bytes) { return Dpapi(bytes, false); }

    private static byte[] PasswordBytes(SecureString password)
    {
        IntPtr pointer = Marshal.SecureStringToGlobalAllocUnicode(password);
        char[] chars = new char[password.Length];
        try
        {
            Marshal.Copy(pointer, chars, 0, chars.Length);
            return Encoding.UTF8.GetBytes(chars);
        }
        finally
        {
            Array.Clear(chars, 0, chars.Length);
            Marshal.ZeroFreeGlobalAllocUnicode(pointer);
        }
    }

    public static bool SamePassword(SecureString first, SecureString second)
    {
        byte[] a = PasswordBytes(first), b = PasswordBytes(second);
        try { return Equal(a, b); }
        finally { Array.Clear(a, 0, a.Length); Array.Clear(b, 0, b.Length); }
    }

    private static bool Equal(byte[] a, byte[] b)
    {
        int difference = a.Length ^ b.Length;
        for (int i = 0; i < Math.Min(a.Length, b.Length); i++) difference |= a[i] ^ b[i];
        return difference == 0;
    }

    private static byte[] Derive(SecureString password, byte[] salt)
    {
        byte[] bytes = PasswordBytes(password);
        try
        {
            using (var kdf = new Rfc2898DeriveBytes(bytes, salt, Iterations, HashAlgorithmName.SHA256))
                return kdf.GetBytes(64);
        }
        finally { Array.Clear(bytes, 0, bytes.Length); }
    }

    private static byte[] Slice(byte[] data, int offset, int count)
    {
        byte[] result = new byte[count];
        Buffer.BlockCopy(data, offset, result, 0, count);
        return result;
    }

    public static byte[] Seal(byte[] plain, SecureString password)
    {
        if (plain.Length > Limit) throw new InvalidDataException("Transfer exceeds the 256 MB limit.");
        byte[] compressed;
        using (var memory = new MemoryStream())
        {
            using (var zip = new GZipStream(memory, CompressionMode.Compress, true))
                zip.Write(plain, 0, plain.Length);
            compressed = memory.ToArray();
        }
        byte[] salt = new byte[32], iv = new byte[16];
        using (var rng = RandomNumberGenerator.Create()) { rng.GetBytes(salt); rng.GetBytes(iv); }
        byte[] keys = Derive(password, salt);
        try
        {
            byte[] ciphertext;
            using (var aes = Aes.Create())
            {
                aes.Key = Slice(keys, 0, 32);
                aes.IV = iv;
                aes.Mode = CipherMode.CBC;
                aes.Padding = PaddingMode.PKCS7;
                using (var encrypt = aes.CreateEncryptor())
                    ciphertext = encrypt.TransformFinalBlock(compressed, 0, compressed.Length);
            }
            using (var memory = new MemoryStream())
            {
                memory.Write(Magic, 0, Magic.Length);
                memory.Write(salt, 0, salt.Length);
                memory.Write(iv, 0, iv.Length);
                memory.Write(ciphertext, 0, ciphertext.Length);
                byte[] authenticated = memory.ToArray();
                using (var mac = new HMACSHA256(Slice(keys, 32, 32)))
                {
                    byte[] tag = mac.ComputeHash(authenticated);
                    memory.Write(tag, 0, tag.Length);
                }
                return memory.ToArray();
            }
        }
        finally { Array.Clear(keys, 0, keys.Length); Array.Clear(compressed, 0, compressed.Length); }
    }

    public static byte[] Open(byte[] archive, SecureString password)
    {
        int header = Magic.Length + 48;
        if (archive.Length < header + 48 || archive.Length > Limit ||
            !Equal(Magic, Slice(archive, 0, Magic.Length)) || (archive.Length - header - 32) % 16 != 0)
            throw new InvalidDataException("Unsupported or damaged Muisland transfer file.");
        byte[] keys = Derive(password, Slice(archive, Magic.Length, 32));
        byte[] compressed = null;
        try
        {
            // Authenticate the complete header and ciphertext before decrypting.
            using (var mac = new HMACSHA256(Slice(keys, 32, 32)))
            {
                if (!Equal(mac.ComputeHash(archive, 0, archive.Length - 32),
                    Slice(archive, archive.Length - 32, 32)))
                    throw new CryptographicException("Wrong password or damaged transfer file.");
            }
            using (var aes = Aes.Create())
            {
                aes.Key = Slice(keys, 0, 32);
                aes.IV = Slice(archive, Magic.Length + 32, 16);
                aes.Mode = CipherMode.CBC;
                aes.Padding = PaddingMode.PKCS7;
                using (var decrypt = aes.CreateDecryptor())
                    compressed = decrypt.TransformFinalBlock(archive, header, archive.Length - header - 32);
            }
            using (var input = new MemoryStream(compressed))
            using (var zip = new GZipStream(input, CompressionMode.Decompress))
            using (var output = new MemoryStream())
            {
                byte[] buffer = new byte[8192];
                int count;
                while ((count = zip.Read(buffer, 0, buffer.Length)) > 0)
                {
                    if (output.Length + count > Limit) throw new InvalidDataException("Transfer is too large.");
                    output.Write(buffer, 0, count);
                }
                Array.Clear(buffer, 0, buffer.Length);
                return output.ToArray();
            }
        }
        finally
        {
            Array.Clear(keys, 0, keys.Length);
            if (compressed != null) Array.Clear(compressed, 0, compressed.Length);
        }
    }

    public static void WriteNew(string path, byte[] bytes)
    {
        using (var file = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None))
        {
            file.Write(bytes, 0, bytes.Length);
            file.Flush(true);
        }
    }

    // SQLite only sees copies of the cookie DB, including its WAL. Cookie values
    // remain encrypted on disk. Legacy DPAPI values travel inside the sealed file.
    public sealed class Cookies : IDisposable
    {
        private IntPtr database;
        public bool UsesAes { get; private set; }
        [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
        private static extern int sqlite3_open_v2(byte[] path, out IntPtr db, int flags, IntPtr vfs);
        [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
        private static extern int sqlite3_close(IntPtr db);
        [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
        private static extern int sqlite3_prepare_v2(IntPtr db, byte[] sql, int size, out IntPtr statement, IntPtr tail);
        [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
        private static extern int sqlite3_step(IntPtr statement);
        [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
        private static extern int sqlite3_finalize(IntPtr statement);
        [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
        private static extern long sqlite3_column_int64(IntPtr statement, int column);
        [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
        private static extern int sqlite3_column_bytes(IntPtr statement, int column);
        [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
        private static extern IntPtr sqlite3_column_blob(IntPtr statement, int column);
        [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
        private static extern int sqlite3_bind_blob(IntPtr statement, int index, byte[] bytes, int length, IntPtr destructor);
        [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
        private static extern int sqlite3_bind_int64(IntPtr statement, int index, long value);
        [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
        private static extern int sqlite3_wal_checkpoint_v2(IntPtr db, IntPtr name, int mode, out int log, out int done);

        public Cookies(string path)
        {
            int status = sqlite3_open_v2(Encoding.UTF8.GetBytes(path + "\0"), out database, 2, IntPtr.Zero);
            if (status != 0) { Dispose(); throw new InvalidDataException("Could not open saved cookie database."); }
        }
        private IntPtr Prepare(string sql)
        {
            IntPtr statement;
            if (sqlite3_prepare_v2(database, Encoding.UTF8.GetBytes(sql + "\0"), -1, out statement, IntPtr.Zero) != 0)
                throw new InvalidDataException("Unsupported saved cookie database.");
            return statement;
        }
        public Dictionary<long, byte[]> Legacy()
        {
            var result = new Dictionary<long, byte[]>();
            IntPtr statement = Prepare("SELECT rowid, encrypted_value FROM cookies");
            try
            {
                int status;
                while ((status = sqlite3_step(statement)) == 100)
                {
                    int length = sqlite3_column_bytes(statement, 1);
                    if (length == 0) continue;
                    if (length > Limit) throw new InvalidDataException("Cookie is too large.");
                    byte[] value = new byte[length];
                    Marshal.Copy(sqlite3_column_blob(statement, 1), value, 0, length);
                    if (length >= 3 && value[0] == 'v' && value[1] == '1' && value[2] == '0')
                    {
                        UsesAes = true;
                        continue;
                    }
                    if (length >= 3 && value[0] == 'v' && value[1] == '2' && value[2] == '0')
                        throw new InvalidDataException("This account uses app-bound cookies, which this transfer format cannot migrate.");
                    result.Add(sqlite3_column_int64(statement, 0), Unprotect(value));
                }
                if (status != 101) throw new InvalidDataException("Could not read saved cookies.");
                return result;
            }
            finally { sqlite3_finalize(statement); }
        }
        public void Reprotect(long row, byte[] plain)
        {
            IntPtr statement = Prepare("UPDATE cookies SET encrypted_value=?1 WHERE rowid=?2");
            byte[] encrypted = Protect(plain);
            try
            {
                if (sqlite3_bind_blob(statement, 1, encrypted, encrypted.Length, new IntPtr(-1)) != 0 ||
                    sqlite3_bind_int64(statement, 2, row) != 0 || sqlite3_step(statement) != 101)
                    throw new InvalidDataException("Could not re-encrypt saved cookie.");
            }
            finally { sqlite3_finalize(statement); }
        }
        public void Checkpoint()
        {
            int log, done;
            if (sqlite3_wal_checkpoint_v2(database, IntPtr.Zero, 3, out log, out done) != 0)
                throw new IOException("Could not finish the saved cookie database checkpoint.");
        }
        public void Dispose()
        {
            if (database != IntPtr.Zero) { sqlite3_close(database); database = IntPtr.Zero; }
        }
    }
}
