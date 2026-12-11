// Portable C++14 threading layer for Crunch task_pool and synchronization primitives.
#pragma once

#include "crn_atomics.h"
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <deque>
#include <mutex>
#include <thread>
#include <vector>

namespace crnlib {

extern uint g_number_of_processors;

void crn_threading_init();

typedef uint64 crn_thread_id_t;
inline crn_thread_id_t crn_get_current_thread_id() {
    return static_cast<crn_thread_id_t>(
        std::hash<std::thread::id>{}(std::this_thread::get_id()));
}

inline void crn_sleep(unsigned int milliseconds) {
    std::this_thread::sleep_for(std::chrono::milliseconds(milliseconds));
}

inline uint crn_get_max_helper_threads() {
    return g_number_of_processors > 1 ? (g_number_of_processors - 1) : 0;
}

class mutex {
    CRNLIB_NO_COPY_OR_ASSIGNMENT_OP(mutex);

  public:
    inline mutex(unsigned int spin_count = 0) { (void)spin_count; }
    inline ~mutex() {}
    inline void lock() { m_mutex.lock(); }
    inline void unlock() { m_mutex.unlock(); }
    inline void set_spin_count(unsigned int count) { (void)count; }

  private:
    std::mutex m_mutex;
};

class scoped_mutex {
    scoped_mutex(const scoped_mutex&);
    scoped_mutex& operator=(const scoped_mutex&);

  public:
    inline scoped_mutex(mutex& lock) : m_lock(lock) { m_lock.lock(); }
    inline ~scoped_mutex() { m_lock.unlock(); }

  private:
    mutex& m_lock;
};

class spinlock {
    spinlock(const spinlock&);
    spinlock& operator=(const spinlock&);

  public:
    inline spinlock() {}

    inline void lock(uint32 max_spins = 4096, bool yielding = true, bool memoryBarrier = true) {
        (void)memoryBarrier;
        uint32 spins = 0;
        while (m_flag.test_and_set(std::memory_order_acquire)) {
            if (yielding && ++spins >= max_spins) {
                std::this_thread::yield();
                spins = 0;
            }
        }
    }

    inline void lock_no_barrier(uint32 max_spins = 4096, bool yielding = true) {
        lock(max_spins, yielding, false);
    }

    inline void unlock() { m_flag.clear(std::memory_order_release); }
    inline void unlock_no_barrier() { m_flag.clear(std::memory_order_release); }

  private:
    std::atomic_flag m_flag = ATOMIC_FLAG_INIT;
};

class scoped_spinlock {
    scoped_spinlock(const scoped_spinlock&);
    scoped_spinlock& operator=(const scoped_spinlock&);

  public:
    inline scoped_spinlock(spinlock& lock) : m_lock(lock) { m_lock.lock(); }
    inline ~scoped_spinlock() { m_lock.unlock(); }

  private:
    spinlock& m_lock;
};

class semaphore {
    CRNLIB_NO_COPY_OR_ASSIGNMENT_OP(semaphore);

  public:
    inline semaphore(long initialCount = 0, long maximumCount = 1, const char* pName = NULL)
        : m_count(initialCount), m_max(maximumCount) {
        (void)pName;
    }
    inline ~semaphore() {}

    inline void release(long releaseCount = 1, long* pPreviousCount = NULL) {
        std::unique_lock<std::mutex> lock(m_mutex);
        if (pPreviousCount)
            *pPreviousCount = m_count;
        m_count += releaseCount;
        if (m_count > m_max)
            m_count = m_max;
        if (releaseCount == 1)
            m_cv.notify_one();
        else
            m_cv.notify_all();
    }

    inline bool wait(uint32 milliseconds = cUINT32_MAX) {
        std::unique_lock<std::mutex> lock(m_mutex);
        if (milliseconds == cUINT32_MAX) {
            m_cv.wait(lock, [this] { return m_count > 0; });
            --m_count;
            return true;
        }
        const bool ok = m_cv.wait_for(
            lock, std::chrono::milliseconds(milliseconds), [this] { return m_count > 0; });
        if (ok)
            --m_count;
        return ok;
    }

  private:
    std::mutex m_mutex;
    std::condition_variable m_cv;
    long m_count;
    long m_max;
};

class task_pool {
  public:
    enum { cMaxThreads = 16 };

    inline task_pool() : m_num_threads(0), m_pending(0), m_exit(false) {}
    inline explicit task_pool(uint num_threads) : m_num_threads(0), m_pending(0), m_exit(false) {
        init(num_threads);
    }
    inline ~task_pool() { deinit(); }

    inline bool init(uint num_threads) {
        if (num_threads > cMaxThreads)
            num_threads = cMaxThreads;
        deinit();
        if (num_threads == 0)
            return true;
        m_exit = false;
        m_threads.reserve(num_threads);
        try {
            for (uint i = 0; i < num_threads; ++i) {
                m_threads.emplace_back([this] { worker_loop(); });
            }
        } catch (...) {
            deinit();
            return false;
        }
        m_num_threads = static_cast<uint>(m_threads.size());
        return true;
    }

    inline void deinit() {
        if (!m_threads.empty()) {
            join();
            {
                std::lock_guard<std::mutex> lock(m_mutex);
                m_exit = true;
            }
            m_work_cv.notify_all();
            for (auto& t : m_threads) {
                if (t.joinable())
                    t.join();
            }
            m_threads.clear();
            m_num_threads = 0;
            m_exit = false;
        }
    }

    inline uint get_num_threads() const { return m_num_threads; }
    inline uint get_num_outstanding_tasks() const {
        std::lock_guard<std::mutex> lock(m_mutex);
        return static_cast<uint>(m_pending);
    }

    typedef void (*task_callback_func)(uint64 data, void* pData_ptr);

    class executable_task {
      public:
        virtual ~executable_task() {}
        virtual void execute_task(uint64 data, void* pData_ptr) = 0;
    };

    inline bool queue_task(task_callback_func pFunc, uint64 data = 0, void* pData_ptr = NULL) {
        if (m_num_threads == 0) {
            pFunc(data, pData_ptr);
            return true;
        }
        {
            std::lock_guard<std::mutex> lock(m_mutex);
            m_queue.push_back(task_item{pFunc, NULL, data, pData_ptr});
            ++m_pending;
        }
        m_work_cv.notify_one();
        return true;
    }

    inline bool queue_task(executable_task* pObj, uint64 data = 0, void* pData_ptr = NULL) {
        if (m_num_threads == 0) {
            pObj->execute_task(data, pData_ptr);
            return true;
        }
        {
            std::lock_guard<std::mutex> lock(m_mutex);
            m_queue.push_back(task_item{NULL, pObj, data, pData_ptr});
            ++m_pending;
        }
        m_work_cv.notify_one();
        return true;
    }

    template <typename S, typename T>
    inline bool queue_object_task(S* pObject, T pObject_method, uint64 data = 0,
                                  void* pData_ptr = NULL);

    template <typename S, typename T>
    inline bool queue_multiple_object_tasks(S* pObject, T pObject_method, uint64 first_data,
                                            uint num_tasks, void* pData_ptr = NULL);

    inline void join() {
        if (m_num_threads == 0)
            return;
        std::unique_lock<std::mutex> lock(m_mutex);
        while (m_pending > 0) {
            if (!m_queue.empty()) {
                task_item item = m_queue.front();
                m_queue.pop_front();
                lock.unlock();
                run_item(item);
                lock.lock();
                if (--m_pending == 0)
                    m_done_cv.notify_all();
            } else {
                m_done_cv.wait(lock, [this] { return m_pending == 0 || !m_queue.empty(); });
            }
        }
    }

  private:
    struct task_item {
        task_callback_func func;
        executable_task* obj;
        uint64 data;
        void* ptr;
    };

    static inline void run_item(const task_item& item) {
        if (item.obj)
            item.obj->execute_task(item.data, item.ptr);
        else if (item.func)
            item.func(item.data, item.ptr);
    }

    inline void worker_loop() {
        std::unique_lock<std::mutex> lock(m_mutex);
        for (;;) {
            m_work_cv.wait(lock, [this] { return m_exit || !m_queue.empty(); });
            if (m_exit && m_queue.empty())
                return;
            task_item item = m_queue.front();
            m_queue.pop_front();
            lock.unlock();
            run_item(item);
            lock.lock();
            if (--m_pending == 0)
                m_done_cv.notify_all();
        }
    }

    uint m_num_threads;
    mutable std::mutex m_mutex;
    std::condition_variable m_work_cv;
    std::condition_variable m_done_cv;
    std::deque<task_item> m_queue;
    size_t m_pending;
    bool m_exit;
    std::vector<std::thread> m_threads;
};

enum object_task_flags {
    cObjectTaskFlagDefault = 0,
    cObjectTaskFlagDeleteAfterExecution = 1
};

template <typename T>
class object_task : public task_pool::executable_task {
  public:
    typedef void (T::*object_method_ptr)(uint64 data, void* pData_ptr);

    object_task(T* pObject, object_method_ptr pMethod, uint flags = cObjectTaskFlagDefault)
        : m_pObject(pObject), m_pMethod(pMethod), m_flags(flags) {}

    virtual void execute_task(uint64 data, void* pData_ptr) {
        (m_pObject->*m_pMethod)(data, pData_ptr);
        if (m_flags & cObjectTaskFlagDeleteAfterExecution)
            crnlib_delete(this);
    }

  protected:
    T* m_pObject;
    object_method_ptr m_pMethod;
    uint m_flags;
};

template <typename S, typename T>
inline bool task_pool::queue_object_task(S* pObject, T pObject_method, uint64 data,
                                         void* pData_ptr) {
    if (m_num_threads == 0) {
        (pObject->*pObject_method)(data, pData_ptr);
        return true;
    }
    object_task<S>* pTask =
        crnlib_new<object_task<S> >(pObject, pObject_method, cObjectTaskFlagDeleteAfterExecution);
    if (!pTask)
        return false;
    return queue_task(pTask, data, pData_ptr);
}

template <typename S, typename T>
inline bool task_pool::queue_multiple_object_tasks(S* pObject, T pObject_method, uint64 first_data,
                                                   uint num_tasks, void* pData_ptr) {
    if (!num_tasks)
        return true;
    if (m_num_threads == 0) {
        for (uint i = 0; i < num_tasks; ++i)
            (pObject->*pObject_method)(first_data + i, pData_ptr);
        return true;
    }
    for (uint i = 0; i < num_tasks; ++i) {
        if (!queue_object_task(pObject, pObject_method, first_data + i, pData_ptr))
            return false;
    }
    return true;
}

}  // namespace crnlib
