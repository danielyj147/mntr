import FSKit

extension MntrVolume {
    var supportedVolumeCapabilities: FSVolume.SupportedCapabilities {
        let capabilities = FSVolume.SupportedCapabilities()
        capabilities.caseFormat = .insensitiveCasePreserving
        capabilities.supports64BitObjectIDs = true
        capabilities.supportsPersistentObjectIDs = true
        capabilities.supportsHardLinks = false
        capabilities.supportsSymbolicLinks = false
        capabilities.supportsHiddenFiles = true
        capabilities.supports2TBFiles = true
        return capabilities
    }

    var volumeStatistics: FSStatFSResult {
        let statistics = FSStatFSResult(fileSystemTypeName: "mntr")
        guard let space = try? engine.space() else {
            return statistics
        }
        let clusterSize = Int(space.cluster_size)
        statistics.blockSize = clusterSize
        statistics.ioSize = max(clusterSize, 1 << 20)
        statistics.totalBlocks = space.total_clusters
        statistics.freeBlocks = space.free_clusters
        statistics.availableBlocks = space.free_clusters
        statistics.usedBlocks = space.total_clusters - space.free_clusters
        return statistics
    }
}

extension MntrVolume {
    var maximumLinkCount: Int {
        1
    }

    var maximumNameLength: Int {
        255
    }

    var restrictsOwnershipChanges: Bool {
        true
    }

    var truncatesLongNames: Bool {
        false
    }

    var maximumFileSize: UInt64 {
        UInt64(Int64.max)
    }
}
