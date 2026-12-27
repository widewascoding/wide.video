#pragma once

#include <QByteArray>
#include <QJsonObject>
#include <QJsonValue>
#include <QString>
#include <QTcpSocket>

struct RpcReply {
    bool ok = false;
    QJsonValue result;
    QString error;
};

/// Newline-delimited JSON-RPC 2.0 client for a running `widevideo serve` endpoint.
/// Calls are synchronous (blocking) for this first shell slice: a preview still
/// takes about a second and a short render a few seconds.
class RpcClient {
public:
    bool attach(const QString &sessionDir, QString *error);
    void detach();
    bool isConnected() const;

    RpcReply call(const QString &method, const QJsonObject &params = QJsonObject());

private:
    bool readLine(QByteArray &line, int timeoutMs);
    QTcpSocket m_socket;
    QByteArray m_buffer;
    qint64 m_nextId = 1;
};
