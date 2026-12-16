# frozen_string_literal: true

require "base64"
require "json"

module Railwork
  module Firebase
    class FirestoreError < StandardError
      attr_reader :status

      def initialize(message, status = 500)
        @status = status
        super(message)
      end
    end

    # Zero-gRPC Firestore v1 REST client over Railwork::HTTP (host_http_fetch)
    # and native Rust JSON.
    class Firestore
      module ValueCodec
        module_function

        def encode_fields(hash)
          hash.each_with_object({}) { |(k, v), out| out[k.to_s] = encode_value(v) }
        end

        def encode_value(val)
          case val
          when nil then { "nullValue" => nil }
          when true, false then { "booleanValue" => val }
          when Integer then { "integerValue" => val.to_s }
          when Float then { "doubleValue" => val }
          when Time then { "timestampValue" => val.utc.strftime("%Y-%m-%dT%H:%M:%S.%6NZ") }
          when Array then { "arrayValue" => { "values" => val.map { |v| encode_value(v) } } }
          when Hash then { "mapValue" => { "fields" => encode_fields(val) } }
          else
            s = val.to_s
            if s.encoding == Encoding::BINARY && !s.valid_encoding?
              { "bytesValue" => Base64.strict_encode64(s) }
            else
              { "stringValue" => s }
            end
          end
        end

        def decode_fields(fields)
          return {} unless fields.is_a?(Hash)

          fields.each_with_object({}) { |(k, v), out| out[k.to_s] = decode_value(v) }
        end

        def decode_value(v)
          return nil unless v.is_a?(Hash)
          return nil if v.key?("nullValue")
          return v["booleanValue"] if v.key?("booleanValue")
          return v["integerValue"].to_i if v.key?("integerValue")
          return v["doubleValue"].to_f if v.key?("doubleValue")
          return v["stringValue"] if v.key?("stringValue")
          return v["timestampValue"] if v.key?("timestampValue")
          return Base64.decode64(v["bytesValue"]) if v.key?("bytesValue")
          if v.key?("arrayValue")
            return Array(v.dig("arrayValue", "values")).map { |item| decode_value(item) }
          end
          if v.key?("mapValue")
            return decode_fields(v.dig("mapValue", "fields"))
          end

          nil
        end
      end

      attr_reader :project_id, :database_id, :base_url

      def initialize(project_id:, database_id: "(default)", service_account: nil, auth_token: nil, base_url: nil)
        @project_id = project_id.to_s
        @database_id = database_id.to_s
        @service_account = service_account
        @auth_token = auth_token
        emu = ENV["FIRESTORE_EMULATOR_HOST"]
        @base_url = (base_url || (emu && !emu.empty? ? "http://#{emu}/v1" : "https://firestore.googleapis.com/v1")).sub(%r{/\z}, "")
      end

      def get_document(path)
        res = request("GET", "#{documents_root}/#{path.sub(%r{\A/}, '')}")
        unwrap_document(res)
      end

      def create_document(collection, fields, document_id: nil)
        url = +"#{documents_root}/#{collection.sub(%r{\A/}, '')}"
        url << "?documentId=#{document_id}" if document_id
        res = request("POST", url, { "fields" => ValueCodec.encode_fields(fields) })
        unwrap_document(res)
      end

      def set_document(path, fields)
        res = request("PATCH", "#{documents_root}/#{path.sub(%r{\A/}, '')}", { "fields" => ValueCodec.encode_fields(fields) })
        unwrap_document(res)
      end

      def update_document(path, fields)
        mask = fields.keys.map { |k| "updateMask.fieldPaths=#{k}" }.join("&")
        url = "#{documents_root}/#{path.sub(%r{\A/}, '')}?#{mask}"
        res = request("PATCH", url, { "fields" => ValueCodec.encode_fields(fields) })
        unwrap_document(res)
      end

      def delete_document(path)
        request("DELETE", "#{documents_root}/#{path.sub(%r{\A/}, '')}")
        true
      end

      def list_documents(collection, page_size: 50)
        res = request("GET", "#{documents_root}/#{collection.sub(%r{\A/}, '')}?pageSize=#{page_size.to_i}")
        Array(res["documents"]).map { |doc| unwrap_document(doc) }
      end

      def run_query(collection, where: nil, order_by: nil, limit: nil)
        sq = { "from" => [{ "collectionId" => collection.to_s }] }
        if where
          field, op, value = where
          sq["where"] = {
            "fieldFilter" => {
              "field" => { "fieldPath" => field.to_s },
              "op" => op.to_s,
              "value" => ValueCodec.encode_value(value),
            },
          }
        end
        if order_by
          f, dir = order_by
          sq["orderBy"] = [{ "field" => { "fieldPath" => f.to_s }, "direction" => (dir || "ASCENDING").to_s }]
        end
        sq["limit"] = limit.to_i if limit

        res = request("POST", "#{documents_root}:runQuery", { "structuredQuery" => sq })
        Array(res).filter_map { |row| row["document"] ? unwrap_document(row["document"]) : nil }
      end

      def commit_transforms(path, transforms)
        doc_name = "projects/#{@project_id}/databases/#{@database_id}/documents/#{path.sub(%r{\A/}, '')}"
        field_transforms = transforms.map do |t|
          if t[:increment]
            { "fieldPath" => t[:field].to_s, "increment" => ValueCodec.encode_value(t[:increment]) }
          elsif t[:server_timestamp]
            { "fieldPath" => t[:field].to_s, "setToServerValue" => "REQUEST_TIME" }
          else
            raise FirestoreError, "Unsupported transform: #{t.inspect}"
          end
        end
        request("POST", "#{documents_root}:commit", {
          "writes" => [{
            "transform" => {
              "document" => doc_name,
              "fieldTransforms" => field_transforms,
            },
          }],
        })
      end

      private

      def documents_root
        "#{@base_url}/projects/#{@project_id}/databases/#{@database_id}/documents"
      end

      def unwrap_document(doc)
        name = doc["name"].to_s
        {
          "id" => name.split("/").last,
          "name" => name,
          "fields" => ValueCodec.decode_fields(doc["fields"]),
          "createTime" => doc["createTime"],
          "updateTime" => doc["updateTime"],
        }
      end

      def request(method, url, body_obj = nil)
        hdrs = [["accept", "application/json"]]
        token = @auth_token || @service_account&.access_token
        hdrs << ["authorization", "Bearer #{token}"] if token && !token.empty?
        payload = ""
        if body_obj
          hdrs << ["content-type", "application/json"]
          payload = JSON.generate(body_obj)
        end
        status, _rh, raw = Railwork::HTTP.fetch(method, url, hdrs, payload)
        raise FirestoreError.new("Firestore #{method} #{url} -> #{status}: #{raw}", status) unless status.between?(200, 299)

        raw.empty? ? {} : JSON.parse(raw)
      end
    end
  end
end
