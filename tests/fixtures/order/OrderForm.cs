using System;
using System.Data;
using System.Windows.Forms;

namespace Shop
{
    public partial class OrderForm : Form
    {
        private readonly OrderClient client;

        public OrderForm(OrderClient client)
        {
            this.client = client;
            InitializeComponent();
        }

        private void Save_Click(object sender, EventArgs e)
        {
            var rows = new DataTable();
            rows.Columns.Add("Quantity", typeof(int));
            rows.Rows.Add(1);
            client.SaveOrder(rows);
        }
    }
}
