using System;
using System.Data;
using System.Data.SqlClient;
using System.Windows.Forms;

namespace StockLookup
{
    public class StockForm : Form
    {
        private readonly Button queryButton = new Button();
        private readonly StockAdapter adapter;

        public StockForm(StockAdapter adapter)
        {
            this.adapter = adapter;
            this.queryButton.Text = "창고 재고 확인";
            this.queryButton.Click += Query_Click;
        }

        private void Query_Click(object sender, EventArgs e)
        {
            var rows = new DataTable();
            adapter.FillBy(rows);
        }
    }

    public class StockAdapter
    {
        private readonly SqlDataAdapter adapter;

        public StockAdapter()
        {
            this.adapter = new SqlDataAdapter();
            this.adapter.SelectCommand = new SqlCommand();
            this.adapter.SelectCommand.CommandType = CommandType.StoredProcedure;
            this.adapter.SelectCommand.CommandText = "dbo.LookupStock";
        }

        public int FillBy(DataTable rows)
        {
            return this.adapter.Fill(rows);
        }
    }
}
