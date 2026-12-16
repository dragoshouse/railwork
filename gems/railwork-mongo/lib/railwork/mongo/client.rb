# frozen_string_literal: true

require "base64"
require "json"
require "openssl"
require "uri"

module Railwork
  module Mongo
    class Error < StandardError; end

    # Stateless single-threaded MongoDB OP_MSG (opcode 2013) client over
    # Railwork::TCPSocket, with optional HTTPS Data API transport for Vercel Edge.
    # Zero background SDAM monitor threads.
    class Client
      OP_MSG = 2013

      attr_reader :host, :port, :database

      def initialize(uri_or_opts = {})
        opts = parse_options(uri_or_opts)
        @host = opts[:host]
        @port = opts[:port]
        @database = opts[:database]
        @username = opts[:username]
        @password = opts[:password]
        @auth_source = opts[:auth_source] || "admin"
        @tls = opts[:tls]
        @data_api_url = opts[:data_api_url]
        @data_api_key = opts[:data_api_key]
        @data_source = opts[:data_source] || "Cluster0"
        @transport = (@data_api_url && !@data_api_url.empty?) ? :data_api : :wire
        @socket = nil
        @req_id = 0
        @authenticated = false
      end

      def connect
        return self if @transport == :data_api
        return self if @socket && !@socket.closed?

        @authenticated = false
        @socket = Railwork::TCPSocket.connect(@host, @port, @tls)
        hello_res = raw_command(@database, { "hello" => 1 })
        raise Error, "Mongo hello failed: #{hello_res.inspect}" unless hello_res["ok"].to_f >= 1.0

        authenticate_scram! if @username && !@username.empty?
        self
      end

      def close
        @socket&.close
      ensure
        @socket = nil
        @authenticated = false
      end

      def command(doc, db: @database)
        return data_api_command(doc, db) if @transport == :data_api

        connect
        res = raw_command(db, doc)
        raise Error, res["errmsg"] || "MongoDB command error: #{res.inspect}" unless res["ok"].to_f >= 1.0

        res
      end

      def find(collection, filter = {}, projection: nil, sort: nil, limit: 0, skip: 0)
        cmd = { "find" => collection.to_s, "filter" => stringify_keys(filter) }
        cmd["projection"] = stringify_keys(projection) if projection
        cmd["sort"] = stringify_keys(sort) if sort
        cmd["limit"] = limit.to_i if limit.to_i > 0
        cmd["skip"] = skip.to_i if skip.to_i > 0
        res = command(cmd)
        Array(res.dig("cursor", "firstBatch"))
      end

      def find_one(collection, filter = {}, **opts)
        find(collection, filter, **opts.merge(limit: 1)).first
      end

      def insert_one(collection, document)
        doc = stringify_keys(document)
        doc["_id"] ||= Railwork::BSON::ObjectId.new
        res = command({ "insert" => collection.to_s, "documents" => [doc] })
        { "inserted_id" => doc["_id"], "n" => res["n"].to_i }
      end

      def insert_many(collection, documents)
        docs = documents.map do |d|
          s = stringify_keys(d)
          s["_id"] ||= Railwork::BSON::ObjectId.new
          s
        end
        res = command({ "insert" => collection.to_s, "documents" => docs })
        { "inserted_ids" => docs.map { |d| d["_id"] }, "n" => res["n"].to_i }
      end

      def update_one(collection, filter, update, upsert: false)
        res = command({
          "update" => collection.to_s,
          "updates" => [{
            "q" => stringify_keys(filter),
            "u" => stringify_keys(update),
            "upsert" => !!upsert,
            "multi" => false,
          }],
        })
        { "n" => res["n"].to_i, "nModified" => res["nModified"].to_i }
      end

      def update_many(collection, filter, update, upsert: false)
        res = command({
          "update" => collection.to_s,
          "updates" => [{
            "q" => stringify_keys(filter),
            "u" => stringify_keys(update),
            "upsert" => !!upsert,
            "multi" => true,
          }],
        })
        { "n" => res["n"].to_i, "nModified" => res["nModified"].to_i }
      end

      def delete_one(collection, filter)
        res = command({
          "delete" => collection.to_s,
          "deletes" => [{ "q" => stringify_keys(filter), "limit" => 1 }],
        })
        { "deleted_count" => res["n"].to_i }
      end

      def delete_many(collection, filter = {})
        res = command({
          "delete" => collection.to_s,
          "deletes" => [{ "q" => stringify_keys(filter), "limit" => 0 }],
        })
        { "deleted_count" => res["n"].to_i }
      end

      def aggregate(collection, pipeline)
        res = command({
          "aggregate" => collection.to_s,
          "pipeline" => pipeline.map { |s| stringify_keys(s) },
          "cursor" => {},
        })
        Array(res.dig("cursor", "firstBatch"))
      end

      def count_documents(collection, filter = {})
        res = command({ "count" => collection.to_s, "query" => stringify_keys(filter) })
        res["n"].to_i
      end

      private

      def parse_options(input)
        if input.is_a?(String)
          uri = URI.parse(input)
          q = URI.decode_www_form(uri.query.to_s).to_h
          {
            host: uri.host || "127.0.0.1",
            port: uri.port || 27017,
            database: uri.path.to_s.sub(%r{\A/}, "").then { |p| p.empty? ? "test" : p },
            username: uri.user ? URI.decode_www_form_component(uri.user) : nil,
            password: uri.password ? URI.decode_www_form_component(uri.password) : nil,
            auth_source: q["authSource"] || "admin",
            tls: q["tls"] == "true" || q["ssl"] == "true" || uri.scheme == "mongodb+srv",
          }
        else
          h = input.transform_keys(&:to_sym)
          return parse_options(h[:uri]).merge(h) if h[:uri]

          {
            host: (h[:host] || "127.0.0.1").to_s,
            port: (h[:port] || 27017).to_i,
            database: (h[:database] || "test").to_s,
            username: h[:username] || h[:user],
            password: h[:password],
            auth_source: (h[:auth_source] || "admin").to_s,
            tls: !!h[:tls],
            data_api_url: h[:data_api_url],
            data_api_key: h[:data_api_key],
            data_source: h[:data_source],
          }
        end
      end

      def raw_command(db, doc)
        payload = doc.merge("$db" => db.to_s)
        bson_body = Railwork::BSON.serialize(payload)
        @req_id += 1
        # MsgHeader (16 bytes): messageLength(i32), requestID(i32), responseTo(i32), opCode(i32=2013)
        # OP_MSG body: flagBits(u32=0), sectionKind(u8=0), BSON document
        total_len = 16 + 4 + 1 + bson_body.bytesize
        packet = [total_len, @req_id, 0, OP_MSG, 0, 0].pack("V4VC") + bson_body
        @socket.write(packet)

        resp_hdr = @socket.read_exact(16)
        msg_len, _req_id, _resp_to, op_code = resp_hdr.unpack("V4")
        raise Error, "Unexpected Mongo opCode #{op_code}" unless op_code == OP_MSG

        rest = @socket.read_exact(msg_len - 16)
        _flags = rest.byteslice(0, 4).unpack1("V")
        kind = rest.byteslice(4, 1).unpack1("C")
        raise Error, "Unexpected OP_MSG section kind #{kind}" unless kind == 0

        Railwork::BSON.deserialize(rest.byteslice(5..))
      end

      def authenticate_scram!
        nonce = Base64.strict_encode64(OpenSSL::Random.random_bytes(18))
        safe_user = @username.to_s.gsub("=", "=3D").gsub(",", "=2C")
        c_first_bare = "n=#{safe_user},r=#{nonce}"
        c_first = "n,,#{c_first_bare}"

        res1 = raw_command(@auth_source, {
          "saslStart" => 1,
          "mechanism" => "SCRAM-SHA-256",
          "payload" => Railwork::BSON::Binary.new(c_first.b, 0),
          "autoAuthorize" => 1,
        })
        raise Error, res1["errmsg"] || "Mongo saslStart failed" unless res1["ok"].to_f >= 1.0

        conv_id = res1["conversationId"]
        s_first = res1["payload"].respond_to?(:data) ? res1["payload"].data : res1["payload"].to_s
        attrs = s_first.split(",").each_with_object({}) { |p, h| k, v = p.split("=", 2); h[k] = v }

        s_nonce = attrs["r"] or raise(Error, "Mongo SCRAM missing nonce")
        raise Error, "Mongo SCRAM nonce mismatch" unless s_nonce.start_with?(nonce)

        salt = Base64.strict_decode64(attrs["s"])
        iter = attrs["i"].to_i

        salted = OpenSSL::PKCS5.pbkdf2_hmac(@password.to_s, salt, iter, 32, "SHA256")
        c_key = OpenSSL::HMAC.digest("SHA256", salted, "Client Key")
        stored_key = OpenSSL::Digest::SHA256.digest(c_key)
        s_key = OpenSSL::HMAC.digest("SHA256", salted, "Server Key")

        without_proof = "c=biws,r=#{s_nonce}"
        auth_msg = "#{c_first_bare},#{s_first},#{without_proof}"
        c_sig = OpenSSL::HMAC.digest("SHA256", stored_key, auth_msg)
        proof = c_key.bytes.zip(c_sig.bytes).map { |a, b| (a ^ b).chr }.join
        expected_v = Base64.strict_encode64(OpenSSL::HMAC.digest("SHA256", s_key, auth_msg))

        res2 = raw_command(@auth_source, {
          "saslContinue" => 1,
          "conversationId" => conv_id,
          "payload" => Railwork::BSON::Binary.new("#{without_proof},p=#{Base64.strict_encode64(proof)}".b, 0),
        })
        raise Error, res2["errmsg"] || "Mongo saslContinue failed" unless res2["ok"].to_f >= 1.0

        s_final = res2["payload"].respond_to?(:data) ? res2["payload"].data : res2["payload"].to_s
        final_attrs = s_final.split(",").each_with_object({}) { |p, h| k, v = p.split("=", 2); h[k] = v }
        raise Error, "Mongo SCRAM server signature mismatch" unless final_attrs["v"] == expected_v

        unless res2["done"]
          raw_command(@auth_source, {
            "saslContinue" => 1,
            "conversationId" => conv_id,
            "payload" => Railwork::BSON::Binary.new("".b, 0),
          })
        end
        @authenticated = true
      end

      def data_api_command(doc, db)
        action, body = map_cmd_to_data_api(doc, db)
        url = "#{@data_api_url.sub(%r{/\z}, '')}/action/#{action}"
        hdrs = [
          ["content-type", "application/json"],
          ["api-key", @data_api_key.to_s],
        ]
        status, _rh, raw = Railwork::HTTP.fetch("POST", url, hdrs, JSON.generate(body))
        raise Error, "Mongo Data API #{status}: #{raw}" unless status.between?(200, 299)

        parsed = JSON.parse(raw)
        if action == "find"
          { "ok" => 1.0, "cursor" => { "firstBatch" => Array(parsed["documents"]) } }
        elsif action == "insertOne"
          { "ok" => 1.0, "n" => 1, "insertedId" => parsed["insertedId"] }
        else
          parsed.merge("ok" => 1.0)
        end
      end

      def map_cmd_to_data_api(doc, db)
        base = { "dataSource" => @data_source, "database" => db.to_s }
        if doc.key?("find")
          ["find", base.merge("collection" => doc["find"], "filter" => doc["filter"] || {}, "limit" => doc["limit"])]
        elsif doc.key?("insert")
          docs = Array(doc["documents"])
          ["insertOne", base.merge("collection" => doc["insert"], "document" => docs.first)]
        elsif doc.key?("update")
          u = Array(doc["updates"]).first || {}
          ["updateOne", base.merge("collection" => doc["update"], "filter" => u["q"] || {}, "update" => u["u"] || {})]
        elsif doc.key?("delete")
          d = Array(doc["deletes"]).first || {}
          ["deleteOne", base.merge("collection" => doc["delete"], "filter" => d["q"] || {})]
        else
          raise Error, "Unsupported command in Data API fallback: #{doc.keys.join(', ')}"
        end
      end

      def stringify_keys(obj)
        case obj
        when Hash
          obj.each_with_object({}) { |(k, v), out| out[k.to_s] = stringify_keys(v) }
        when Array
          obj.map { |e| stringify_keys(e) }
        else
          obj
        end
      end
    end
  end
end
