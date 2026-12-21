using System.Runtime.InteropServices;
using System.Runtime.Versioning;

namespace Demo.Secrets;

/// <summary>The native CREDENTIALW struct (wincred.h; every pointer is an nint so the struct is blittable).</summary>
[StructLayout(LayoutKind.Sequential)]
internal struct CredentialW
{
    public uint Flags;
    public uint Type;
    public nint TargetName;
    public nint Comment;
    public long LastWritten;
    public uint CredentialBlobSize;
    public nint CredentialBlob;
    public uint Persist;
    public uint AttributeCount;
    public nint Attributes;
    public nint TargetAlias;
    public nint UserName;
}

/// <summary>The size of the native CREDENTIALW struct this assembly marshals (80 on x64, from the documented layout).</summary>
public static class CredentialLayout
{
    public static int Size => Marshal.SizeOf<CredentialW>();
}

/// <summary>advapi32 CredWriteW / CredReadW / CredDeleteW. Compiled everywhere, called only on Windows (SecretStores.Create).</summary>
[SupportedOSPlatform("windows")]
public sealed partial class NativeCredentialApi : ICredentialApi
{
    private const uint CredTypeGeneric = 1;
    private const uint PersistLocalMachine = 2;
    private const int ErrorNotFound = 1168;

    public byte[]? Read(string target)
    {
        if (!CredRead(target, CredTypeGeneric, 0, out var ptr))
        {
            var code = Marshal.GetLastPInvokeError();
            if (code == ErrorNotFound) return null;
            throw new SecretStoreException("CredReadW failed with Win32 error " + code);
        }
        try
        {
            var cred = Marshal.PtrToStructure<CredentialW>(ptr);
            var blob = new byte[cred.CredentialBlobSize];
            if (blob.Length > 0) Marshal.Copy(cred.CredentialBlob, blob, 0, blob.Length);
            return blob;
        }
        finally
        {
            CredFree(ptr);
        }
    }

    public void Write(string target, string userName, byte[] blob)
    {
        var targetPtr = Marshal.StringToHGlobalUni(target);
        var userPtr = Marshal.StringToHGlobalUni(userName);
        var blobPtr = Marshal.AllocHGlobal(Math.Max(blob.Length, 1));
        try
        {
            Marshal.Copy(blob, 0, blobPtr, blob.Length);
            var cred = new CredentialW
            {
                Type = CredTypeGeneric,
                TargetName = targetPtr,
                UserName = userPtr,
                CredentialBlobSize = (uint)blob.Length,
                CredentialBlob = blobPtr,
                Persist = PersistLocalMachine,
            };
            if (!CredWrite(in cred, 0))
                throw new SecretStoreException("CredWriteW failed with Win32 error " + Marshal.GetLastPInvokeError());
        }
        finally
        {
            // the password bytes must not linger in unmanaged memory
            if (blob.Length > 0) Marshal.Copy(new byte[blob.Length], 0, blobPtr, blob.Length);
            Marshal.FreeHGlobal(blobPtr);
            Marshal.FreeHGlobal(userPtr);
            Marshal.FreeHGlobal(targetPtr);
        }
    }

    public bool Delete(string target)
    {
        if (CredDelete(target, CredTypeGeneric, 0)) return true;
        var code = Marshal.GetLastPInvokeError();
        if (code == ErrorNotFound) return false;
        throw new SecretStoreException("CredDeleteW failed with Win32 error " + code);
    }

    [LibraryImport("advapi32.dll", EntryPoint = "CredReadW", SetLastError = true, StringMarshalling = StringMarshalling.Utf16)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool CredRead(string target, uint type, uint flags, out nint credential);

    [LibraryImport("advapi32.dll", EntryPoint = "CredWriteW", SetLastError = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool CredWrite(in CredentialW credential, uint flags);

    [LibraryImport("advapi32.dll", EntryPoint = "CredDeleteW", SetLastError = true, StringMarshalling = StringMarshalling.Utf16)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool CredDelete(string target, uint type, uint flags);

    [LibraryImport("advapi32.dll", EntryPoint = "CredFree")]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static partial void CredFree(nint buffer);
}
