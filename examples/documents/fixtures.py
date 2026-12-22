"""Write the representative synthetic documents used by the qualification."""
import io
from pathlib import Path
import sys

from docx import Document
from openpyxl import Workbook
from PIL import Image, ImageDraw, ImageFont
from reportlab.lib.utils import ImageReader
from reportlab.pdfgen.canvas import Canvas


def picture(lines, size=(1100, 420)):
    image = Image.new("RGB", size, "white")
    draw = ImageDraw.Draw(image)
    for number, line in enumerate(lines):
        draw.text((50, 40 + 75 * number), line, font=ImageFont.load_default(44), fill="black")
    return image


def saved(write):
    data = io.BytesIO()
    write(data)
    return data.getvalue()


def text_pdf(data):
    canvas = Canvas(data, invariant=1)
    pages = [
        ["Meridian Harbour annual report 2025", "The harbour authority employed 214 people at year end.",
         "The new east quay opened on 14 March 2025."],
        ["Cargo handled by terminal, in thousand tonnes", "Terminal    2024    2025",
         "East quay    0    318", "North quay    641    702", "Container yard    1180    1093"],
        ["Outlook", "Dredging of the north channel is planned for 2027. The chart below shows the budget."],
    ]
    for number, lines in enumerate(pages, 1):
        for row, line in enumerate(lines):
            canvas.drawString(60, 760 - 24 * row, line)
        if number == 3:
            chart = picture(["Dredging budget 9.4 million euro"], (1100, 160))
            canvas.drawImage(ImageReader(chart), 60, 560, width=440, height=64)
        canvas.showPage()
    canvas.save()


def scanned_pdf(data):
    canvas = Canvas(data, invariant=1)
    scan = picture(["Invoice INV-20471", "Supplier: Tolland Pumps", "Total due: 1318.50 EUR", "Payment due: 30 June 2026"])
    canvas.drawImage(ImageReader(scan), 50, 480, width=495, height=189)
    canvas.save()


def word(data):
    document = Document()
    document.add_paragraph("Support handbook")
    document.add_paragraph("Customers reach the support desk on weekdays from 08:00 to 17:00.")
    table = document.add_table(rows=0, cols=3)
    for record in [("Plan", "First response", "Monthly price"), ("Bronze", "3 days", "40 euro"),
                   ("Silver", "8 hours", "120 euro"), ("Gold", "45 minutes", "310 euro")]:
        for cell, value in zip(table.add_row().cells, record):
            cell.text = value
    document.add_paragraph("Escalations are approved by the duty manager.")
    document.save(data)


def spreadsheet(data):
    book = Workbook()
    staff, stock = book.active, book.create_sheet("Stock")
    staff.title = "Staff"
    for record in [("Department", "Headcount", "Overtime hours"), ("Finance", 12, 35), ("Logistics", 57, 412),
                   ("Workshop", 23, 96)]:
        staff.append(record)
    for record in [("Part", "On hand", "Reorder at"), ("Impeller", 18, 10), ("Shaft seal", 4, 25), ("Gasket", 260, 100)]:
        stock.append(record)
    book.save(data)


DOCUMENTS = {
    "annual-report.pdf": text_pdf,
    "invoice-scan.pdf": scanned_pdf,
    "pump-room-sign.png": lambda data: picture(
        ["PUMP ROOM 7", "Maximum pressure 16 bar", "Emergency contact extension 4410"]).save(data, "PNG"),
    "support-handbook.docx": word,
    "operations.xlsx": spreadsheet,
}

if __name__ == "__main__":
    folder = Path(sys.argv[1])
    folder.mkdir(parents=True, exist_ok=True)
    for name, write in DOCUMENTS.items():
        (folder / name).write_bytes(saved(write))
