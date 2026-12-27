// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements NolaError logic in the iOS service layer.
// - Interfaces:
//   - NolaError
//   - NetworkingError
//   - LLMError
//   - StorageError
//   - DataSourceError
// - APIs:
//   - none
//
//
//  NolaError.swift
//  Nola
//
//  Unified error domain for the application.
//

import Foundation

/// Top-level error types for Nola.
public enum NolaError: Error {
    case networking(NetworkingError)
    case llm(LLMError)
    case storage(StorageError)
    case dataSource(DataSourceError)
    case unknown(Error)
    
    public var localizedDescription: String {
        switch self {
        case .networking(let e): return e.localizedDescription
        case .llm(let e): return e.localizedDescription
        case .storage(let e): return e.localizedDescription
        case .dataSource(let e): return e.localizedDescription
        case .unknown(let e): return e.localizedDescription
        }
    }
}

extension NolaError: LocalizedError {
    public var errorDescription: String? {
        localizedDescription
    }
}

/// Networking-related errors.
public enum NetworkingError: Error, LocalizedError {
    case notConnected
    case timeout
    case badRequest
    case unauthorized
    case rateLimited
    case serverError(Int)
    case invalidResponse
    case unknown(Error)
    
    public var errorDescription: String? {
        switch self {
        case .notConnected: return NSLocalizedString("autogen.NolaError.be2dc7fc", comment: "AUTOGEN")
        case .timeout: return NSLocalizedString("autogen.NolaError.e41ce24c", comment: "AUTOGEN")
        case .badRequest: return NSLocalizedString("autogen.NolaError.9e9ffd48", comment: "AUTOGEN")
        case .unauthorized: return NSLocalizedString("autogen.NolaError.05017035", comment: "AUTOGEN")
        case .rateLimited: return NSLocalizedString("autogen.NolaError.a465c89c", comment: "AUTOGEN")
        case .serverError(let code):
            return String(
                format: NSLocalizedString("error.networking.server_error", value: "Server error (%d)", comment: "HTTP server error with status code"),
                code
            )
        case .invalidResponse: return NSLocalizedString("autogen.NolaError.ad08ccdc", comment: "AUTOGEN")
        case .unknown(let e):
            return String(
                format: NSLocalizedString("error.networking.unknown", value: "Network error: %@", comment: "Unknown network error"),
                e.localizedDescription
            )
        }
    }
}

/// LLM-related errors.
public enum LLMError: Error, LocalizedError {
    case notConfigured
    case timeout
    case rateLimited
    case decoding
    case network(Error)
    case modelLoadFailed(reason: String)
    case modelNotLoaded
    case inferenceError(String)
    case invalidInput(reason: String)
    case invalidResponse(reason: String)
    case providerFailure(code: String, message: String, retryable: Bool)
    case unknown
    
    public var errorDescription: String? {
        switch self {
        case .notConfigured: return NSLocalizedString("autogen.NolaError.1b17319a", comment: "AUTOGEN")
        case .timeout: return NSLocalizedString("autogen.NolaError.4fe90130", comment: "AUTOGEN")
        case .rateLimited: return NSLocalizedString("autogen.NolaError.4dbe8495", comment: "AUTOGEN")
        case .decoding: return NSLocalizedString("autogen.NolaError.f03719c5", comment: "AUTOGEN")
        case .network(let e):
            return String(
                format: NSLocalizedString("error.llm.network", value: "Model network error: %@", comment: "LLM network error"),
                e.localizedDescription
            )
        case .modelLoadFailed(let reason):
            return String(
                format: NSLocalizedString("error.llm.model_load_failed", value: "Failed to load local model: %@", comment: "Local model load failure"),
                reason
            )
        case .modelNotLoaded: return NSLocalizedString("autogen.NolaError.3d1e8609", comment: "AUTOGEN")
        case .inferenceError(let msg):
            return String(
                format: NSLocalizedString("error.llm.inference_error", value: "Inference error: %@", comment: "Model inference error"),
                msg
            )
        case .invalidInput(let reason):
            return String(
                format: NSLocalizedString("error.llm.invalid_input", value: "Invalid input: %@", comment: "Invalid input error"),
                reason
            )
        case .invalidResponse(let reason):
            return String(
                format: NSLocalizedString("error.llm.invalid_response", value: "Invalid response: %@", comment: "Invalid response error"),
                reason
            )
        case .providerFailure(_, let message, _): return message
        case .unknown: return NSLocalizedString("autogen.NolaError.239f2c07", comment: "AUTOGEN")
        }
    }
}

/// Storage-related errors.
public enum StorageError: Error, LocalizedError {
    case saveFailed(String)
    case loadFailed(String)
    case deleteFailed(String)
    case corruptedData
    
    public var errorDescription: String? {
        switch self {
        case .saveFailed(let msg):
            return String(
                format: NSLocalizedString("error.storage.save_failed", value: "Save failed: %@", comment: "Storage save failure"),
                msg
            )
        case .loadFailed(let msg):
            return String(
                format: NSLocalizedString("error.storage.load_failed", value: "Load failed: %@", comment: "Storage load failure"),
                msg
            )
        case .deleteFailed(let msg):
            return String(
                format: NSLocalizedString("error.storage.delete_failed", value: "Delete failed: %@", comment: "Storage delete failure"),
                msg
            )
        case .corruptedData: return NSLocalizedString("autogen.NolaError.4a919919", comment: "AUTOGEN")
        }
    }
}

/// Data source access errors.
public enum DataSourceError: Error, LocalizedError {
    case permissionDenied(source: String)
    case noData
    case parsingFailed
    case unknown(Error)
    
    public var errorDescription: String? {
        switch self {
        case .permissionDenied(let src):
            return String(
                format: NSLocalizedString("error.data_source.permission_denied", value: "%@ permission denied", comment: "Data source permission denied"),
                src
            )
        case .noData: return NSLocalizedString("autogen.NolaError.3a1e2e0f", comment: "AUTOGEN")
        case .parsingFailed: return NSLocalizedString("autogen.NolaError.7799860c", comment: "AUTOGEN")
        case .unknown(let e):
            return String(
                format: NSLocalizedString("error.data_source.unknown", value: "Data source error: %@", comment: "Unknown data source error"),
                e.localizedDescription
            )
        }
    }
}

// MARK: - Convenience Constructors

extension NolaError {
    static func modelLoadFailed(reason: String) -> NolaError {
        return .llm(.modelLoadFailed(reason: reason))
    }
    
    static var modelNotLoaded: NolaError {
        return .llm(.modelNotLoaded)
    }
    
    static var timeout: NolaError {
        return .llm(.timeout)
    }
    
    static func invalidInput(reason: String) -> NolaError {
        return .llm(.invalidInput(reason: reason))
    }
    
    static func invalidResponse(reason: String) -> NolaError {
        return .llm(.invalidResponse(reason: reason))
    }
    
    static func inferenceError(_ message: String) -> NolaError {
        return .llm(.inferenceError(message))
    }
}
