WITH english_reasons(previous, translation) AS (
    VALUES
        ('Nhãn VIB có nhiều giá trị mâu thuẫn', 'A VIB field has conflicting values'),
        ('Định dạng tiền VND cần đối chiếu', 'The VND amount format needs review'),
        ('Tiền VND vượt giới hạn', 'The VND amount exceeds the supported range'),
        ('Thiếu tổng phải trả', 'Missing total amount due'),
        ('Thiếu hạn trả', 'Missing payment due date'),
        ('Thiếu ngày chốt kỳ. Cần xác nhận kỳ', 'Missing statement date. Confirm the statement period'),
        ('Các trường sao kê mâu thuẫn', 'The statement fields are inconsistent'),
        ('Thiếu FINANCE_VIB_PDF_PASSWORD', 'Missing FINANCE_VIB_PDF_PASSWORD'),
        ('Không mở được PDF. Kiểm tra mật khẩu và thuật toán mã hóa', 'Could not open the PDF. Check the password and encryption method'),
        ('Không đọc được nội dung trang', 'Could not read the PDF page contents'),
        ('Không chuẩn hóa được text PDF', 'Could not normalize the PDF text'),
        ('Không chuẩn hóa được trang PDF', 'Could not normalize the PDF page'),
        ('Không trích được text PDF', 'Could not extract text from the PDF'),
        ('Không đọc được PDF gốc hoặc checksum sai. Kiểm tra storage và thử lại', 'Could not read or verify the original PDF. Check storage and try again'),
        ('Kỳ trùng hoặc dữ liệu xung đột. Xác nhận sao kê đích trong mục đối chiếu', 'Duplicate statement period or conflicting data. Confirm the target statement under Needs Review'),
        ('Ngày không hợp lệ', 'Invalid date')
)
UPDATE pdf_sources
SET review_reason = english_reasons.translation
FROM english_reasons
WHERE pdf_sources.review_reason = english_reasons.previous;
