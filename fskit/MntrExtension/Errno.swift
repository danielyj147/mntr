import FSKit

func posixError(_ code: Int32) -> any Error {
    fs_errorForPOSIXError(code)
}

func check(_ code: Int32) throws {
    if code != 0 {
        throw posixError(code)
    }
}

func errnoCode(of error: any Error) -> Int32 {
    let error = error as NSError
    return error.domain == NSPOSIXErrorDomain ? Int32(error.code) : EIO
}
