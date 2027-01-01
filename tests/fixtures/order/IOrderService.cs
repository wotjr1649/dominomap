using System.Data;
using System.ServiceModel;

namespace Shop
{
    [ServiceContract]
    public interface IOrderService
    {
        [OperationContract]
        void SaveOrder(DataTable rows);
    }
}
