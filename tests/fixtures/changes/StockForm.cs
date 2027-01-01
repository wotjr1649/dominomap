using System;
using System.Data;
using System.Windows.Forms;

namespace Warehouse
{
    public partial class StockForm : Form
    {
        private readonly StockAdapter stockAdapter;
        private readonly DataTable rows;

        public StockForm(StockAdapter stockAdapter, DataTable rows)
        {
            this.stockAdapter = stockAdapter;
            this.rows = rows;
            InitializeComponent();
        }

        private void Query_Click(object sender, EventArgs e)
        {
            var locations = new DataTable();
            var locationAdapter = new LocationAdapter();
            stockAdapter.FillBy(rows);
            locationAdapter.FillBy(locations);
        }

        private void Save_Click(object sender, EventArgs e)
        {
            stockAdapter.Update(rows);
        }

        private void Change_Click(object sender, EventArgs e)
        {
            var changes = rows.GetChanges(DataRowState.Modified);
            if (changes != null)
            {
                stockAdapter.Update(changes);
            }
        }
    }
}
