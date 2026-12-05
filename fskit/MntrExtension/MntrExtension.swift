import ExtensionFoundation
import FSKit

@main
struct MntrExtension: UnaryFileSystemExtension {
    let fileSystem = MntrFileSystem()
}
