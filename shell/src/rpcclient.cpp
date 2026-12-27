#include "rpcclient.h"

#include <QFile>
#include <QJsonDocument>
#include <QJsonParseError>

namespace {

QString serverError(const QJsonObject &object) {
    const QJsonValue error = object.value(QStringLiteral("error"));
    if (error.isObject()) {
        const QJsonObject e = error.toObject();
        return QStringLiteral("%1 (code %2)")
            .arg(e.value(QStringLiteral("message")).toString())
            .arg(e.value(QStringLiteral("code")).toInt());
    }
    return error.toString();
}

} // namespace

bool RpcClient::attach(const QString &sessionDir, QString *error) {
    detach();
    const QString discoveryPath = sessionDir + QStringLiteral("/server.json");
    QFile file(discoveryPath);
    if (!file.open(QIODevice::ReadOnly)) {
        if (error) {
            *error = QStringLiteral("cannot open %1: %2").arg(discoveryPath, file.errorString());
        }
        return false;
    }
    QJsonParseError parseError{};
    const QJsonDocument doc = QJsonDocument::fromJson(file.readAll(), &parseError);
    if (parseError.error != QJsonParseError::NoError || !doc.isObject()) {
        if (error) {
            *error = QStringLiteral("invalid %1: %2").arg(discoveryPath, parseError.errorString());
        }
        return false;
    }
    const QJsonObject discovery = doc.object();
    const QString host = discovery.value(QStringLiteral("host")).toString(QStringLiteral("127.0.0.1"));
    const quint16 port = static_cast<quint16>(discovery.value(QStringLiteral("port")).toInt());
    const QString token = discovery.value(QStringLiteral("token")).toString();

    m_socket.connectToHost(host, port);
    if (!m_socket.waitForConnected(3000)) {
        if (error) {
            *error = QStringLiteral("cannot connect to %1:%2: %3")
                         .arg(host)
                         .arg(port)
                         .arg(m_socket.errorString());
        }
        return false;
    }

    const QJsonObject handshake{{QStringLiteral("token"), token}};
    m_socket.write(QJsonDocument(handshake).toJson(QJsonDocument::Compact) + '\n');
    m_socket.flush();
    QByteArray line;
    if (!readLine(line, 5000)) {
        if (error) {
            *error = QStringLiteral("IPC handshake timed out");
        }
        detach();
        return false;
    }
    const QJsonObject reply = QJsonDocument::fromJson(line).object();
    if (reply.value(QStringLiteral("ok")).toBool() != true) {
        if (error) {
            *error = QStringLiteral("IPC handshake rejected: %1").arg(QString::fromUtf8(line.trimmed()));
        }
        detach();
        return false;
    }
    return true;
}

void RpcClient::detach() {
    if (m_socket.state() != QAbstractSocket::UnconnectedState) {
        m_socket.disconnectFromHost();
    }
    m_buffer.clear();
}

bool RpcClient::isConnected() const {
    return m_socket.state() == QAbstractSocket::ConnectedState;
}

bool RpcClient::readLine(QByteArray &line, int timeoutMs) {
    while (!m_buffer.contains('\n')) {
        if (!m_socket.waitForReadyRead(timeoutMs)) {
            return false;
        }
        m_buffer += m_socket.readAll();
    }
    const int newline = m_buffer.indexOf('\n');
    line = m_buffer.left(newline);
    if (line.endsWith('\r')) {
        line.chop(1);
    }
    m_buffer.remove(0, newline + 1);
    return true;
}

RpcReply RpcClient::call(const QString &method, const QJsonObject &params) {
    RpcReply reply;
    if (!isConnected()) {
        reply.error = QStringLiteral("not connected to a widevideo host");
        return reply;
    }
    const qint64 id = m_nextId++;
    const QJsonObject request{
        {QStringLiteral("jsonrpc"), QStringLiteral("2.0")},
        {QStringLiteral("id"), id},
        {QStringLiteral("method"), method},
        {QStringLiteral("params"), params},
    };
    m_socket.write(QJsonDocument(request).toJson(QJsonDocument::Compact) + '\n');
    m_socket.flush();

    QByteArray line;
    if (!readLine(line, 120000)) {
        reply.error = QStringLiteral("no response from widevideo host (%1)").arg(m_socket.errorString());
        return reply;
    }
    QJsonParseError parseError{};
    const QJsonDocument doc = QJsonDocument::fromJson(line, &parseError);
    if (parseError.error != QJsonParseError::NoError || !doc.isObject()) {
        reply.error = QStringLiteral("invalid JSON-RPC response: %1").arg(parseError.errorString());
        return reply;
    }
    const QJsonObject object = doc.object();
    if (object.contains(QStringLiteral("error"))) {
        reply.error = serverError(object);
        return reply;
    }
    reply.ok = true;
    reply.result = object.value(QStringLiteral("result"));
    return reply;
}
