// This file is part of Collomatique (AGPL-3.0-or-later).
//
// It interfaces with COIN-OR CBC (https://github.com/coin-or/Cbc),
// licensed under the Eclipse Public License 2.0.
// The implementation draws inspiration from Cbc_C_Interface.cpp
// by the COIN-OR project contributors.

#include "collo_cbc.h"

#include <OsiClpSolverInterface.hpp>
#include <ClpSimplex.hpp>
#include <CbcModel.hpp>
#include <CbcEventHandler.hpp>
#include <CbcHeuristic.hpp>
#include <CbcSolver.hpp>
#include <CoinPackedMatrix.hpp>
#include <CglPreProcess.hpp>

#include <atomic>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <mutex>
#include <set>
#include <string>
#include <utility>
#include <vector>
#include <iostream>

// CBC publishes the CglPreProcess object that CbcMain1 builds internally through
// this global (defined in libCbcSolver). It is non-null during the solve while
// preprocessing has reduced the model, and lets the event handler postsolve an
// incumbent back to original column space. The symbol is an unmangled global, so
// this plain extern declaration resolves to it at link time.
extern CglPreProcess* cbcPreProcessPointer;

// Expand `child_solution` (child->getNumCols() values) into the parent's column
// space. Returns false if the mapping is absent or does not account for every
// parent column.
//
// CBC sometimes restarts its search on a smaller model ("Cbc0044I Reduced cost
// fixing ... restarting search"): reduced-cost fixing proves that many columns
// cannot take their other value in any improving solution, fixes them, and
// branch and bound starts over on what is left. That restarted model's
// originalColumns() maps its columns into its *parent's* space — not into the
// original problem's — and the parent columns it dropped are exactly the fixed
// ones, so their fixed bound is their value.
//
// Read those bounds from parent->solver(), not continuousSolver(): measured on
// the real case, the continuous solver had zero fixed columns while solver() had
// all 658 of them. solver() carries node-local bounds during a search, which
// would be the wrong thing to read in general; it is safe here specifically
// because these columns do not exist in the child model, so the child's
// branching cannot have touched them. If a future CBC restarts with a different
// reduction that leaves columns unfixed, the resolved[] sweep at the end refuses
// rather than guessing.
static bool expand_to_parent(
    const CbcModel* child,
    const std::vector<double>& child_solution,
    std::vector<double>& out
) {
    const CbcModel* parent = child->parentModel();
    if (!parent)
        return false;
    const int* oc = child->originalColumns();
    if (!oc)
        return false;

    const OsiSolverInterface* ps = parent->solver();
    if (!ps)
        return false;
    const int n = parent->getNumCols();
    const double* lo = ps->getColLower();
    const double* up = ps->getColUpper();

    // Base: every parent column the child dropped must have been fixed, and the
    // fixed bound is its value.
    out.assign(n, 0.0);
    std::vector<bool> resolved(n, false);
    for (int j = 0; j < n; j++) {
        if (up[j] - lo[j] < 1e-9) {
            out[j] = lo[j];
            resolved[j] = true;
        }
    }

    // Overwrite the columns the child kept.
    if (static_cast<size_t>(child->getNumCols()) != child_solution.size())
        return false;
    for (int i = 0; i < child->getNumCols(); i++) {
        const int j = oc[i];
        if (j < 0 || j >= n)
            return false;
        out[j] = child_solution[i];
        resolved[j] = true;
    }

    // Anything neither mapped nor fixed would be a guess. Refuse instead.
    for (int j = 0; j < n; j++) {
        if (!resolved[j])
            return false;
    }
    return true;
}

// Reconstruct the original-space solution for an incumbent that CBC reports in
// its *preprocessed* column space, using CBC's own preprocessing object. This
// follows the recipe from John Forrest's `postprocess.cpp` example (coin-or/Cbc
// mailing list, 2016): clone the preprocessed continuous solver, install the
// incumbent, fix the integer columns, re-solve so continuous columns are
// consistent, then postProcess a *throwaway* clone — postsolve is destructive,
// so a fresh copy is mandatory and is why distinct incumbents don't corrupt each
// other. The postsolved solution lands in cbcPreProcessPointer->originalModel().
//
// Returns false (and leaves `out` untouched) if reconstruction can't be done
// safely — the caller then withholds the vector rather than hand back garbage.
// `model` may be any model CBC reports from; the shape check below is what
// decides whether this one can be mapped.
static bool reconstruct_incumbent(
    const CbcModel* model,
    int32_t orig_num_cols,
    std::vector<double>& out
) {
    const double* incumbent = model->bestSolution();
    if (!incumbent)
        return false;

    if (!cbcPreProcessPointer) {
        // No preprocessing reduction: the incumbent is already in original space.
        if (model->getNumCols() != orig_num_cols)
            return false;  // unexpected shape — don't hand back a wrong-length vector
        out.assign(incumbent, incumbent + orig_num_cols);
        return true;
    }

    // cbcPreProcessPointer covers the *top-level* preprocessing and is not
    // republished when CBC restarts its search on a smaller model ("Cbc0044I
    // ... restarting search"); measured on the real case, it is byte-for-byte
    // the same object before and after. Postsolving a restarted-search
    // incumbent through it directly reads a 398-column vector into a map
    // expecting 1056 and returns success with a wrong answer — objectives off
    // by ~120000, which is far worse than no incumbent at all: the distance
    // cutoff would measure the bound against garbage and never fire.
    //
    // So first expand the incumbent up the parent chain until it lives in the
    // space the published preprocessing describes. One restart level has been
    // observed; nothing rules out two, so loop rather than assume. In the
    // common no-restart case the loop body never runs and `m` stays `model`.
    //
    // CglPreProcess has no presolvedModel(); the preprocessed end of its chain
    // is modifiedModel(numberSolvers() - 1).
    int num_solvers = cbcPreProcessPointer->numberSolvers();
    const OsiSolverInterface* preprocessed =
        (num_solvers > 0) ? cbcPreProcessPointer->modifiedModel(num_solvers - 1) : nullptr;
    if (!preprocessed)
        return false;

    std::vector<double> current(incumbent, incumbent + model->getNumCols());
    const CbcModel* m = model;
    while (m->getNumCols() != preprocessed->getNumCols()) {
        std::vector<double> up_one;
        if (!expand_to_parent(m, current, up_one))
            return false;
        current.swap(up_one);
        m = m->parentModel();
        if (!m)
            return false;
    }

    // `current` is now in preprocessed space; postsolve through a clone of the
    // continuous solver of the model whose shape matches — the top-level one
    // after a walk, `model` itself when no restart happened.
    const OsiSolverInterface* cont = m->continuousSolver();
    auto* clone = dynamic_cast<OsiClpSolverInterface*>(cont ? cont->clone() : nullptr);
    if (!clone)
        return false;

    ClpSimplex* lp = clone->getModelPtr();
    int n = lp->numberColumns();
    if (static_cast<size_t>(n) != current.size()) {
        delete clone;
        return false;
    }
    double* sol = lp->primalColumnSolution();
    double* lower = lp->columnLower();
    double* upper = lp->columnUpper();
    std::memcpy(sol, current.data(), n * sizeof(double));
    for (int i = 0; i < n; i++) {
        if (clone->isInteger(i)) {
            double x = std::floor(sol[i] + 0.5);
            lower[i] = upper[i] = x;
        }
    }
    lp->allSlackBasis();
    lp->initialSolve();
    lp->computeObjectiveValue(false);

    cbcPreProcessPointer->postProcess(*clone, /*deleteStuff=*/false);
    delete clone;

    const OsiSolverInterface* original = cbcPreProcessPointer->originalModel();
    if (!original || original->getNumCols() != orig_num_cols)
        return false;

    const double* orig_solution = original->getColSolution();
    out.assign(orig_solution, orig_solution + orig_num_cols);
    return true;
}

// Objective value of an original-space solution, computed directly from the
// original problem so it is unaffected by any objective offset introduced by
// preprocessing. obj_sense does not change the coefficients, so this matches
// CBC's getObjValue() (which reports the value in the user's sense).
static double original_objective(
    const OsiSolverInterface* solver,
    const std::vector<double>& solution
) {
    const double* obj = solver->getObjCoefficients();
    double value = 0.0;
    for (size_t i = 0; i < solution.size(); i++)
        value += obj[i] * solution[i];
    return value;
}

// Opt-in event tracing, switched on with `COLLO_CBC_DEBUG_EVENTS=1` in the
// environment. It prints one line per *raw* CbcEventHandler event, before any
// of the filtering below, plus one line per handler installation and clone.
//
// It exists because from the Rust side "CBC never called us" and "CBC called us
// and we discarded the event" look exactly the same: both show up as a solve
// that produces no progress. Everything that enforces a limit — the global time
// limit, the after-incumbent time limit, the strategies' distance cutoff — is
// checked inside the callback, so a solve we hear nothing from runs unbounded.
// Output goes to stdout, which is where CBC's own log already goes and which the
// subprocess layer captures.
static bool debug_events() {
    static const bool on = []() {
        const char* v = std::getenv("COLLO_CBC_DEBUG_EVENTS");
        return v && v[0] != '\0' && std::strcmp(v, "0") != 0;
    }();
    return on;
}

static const char* event_name(CbcEventHandler::CbcEvent e) {
    switch (e) {
    case CbcEventHandler::node: return "node";
    case CbcEventHandler::treeStatus: return "treeStatus";
    case CbcEventHandler::solution: return "solution";
    case CbcEventHandler::heuristicSolution: return "heuristicSolution";
    case CbcEventHandler::beforeSolution1: return "beforeSolution1";
    case CbcEventHandler::beforeSolution2: return "beforeSolution2";
    case CbcEventHandler::afterHeuristic: return "afterHeuristic";
    case CbcEventHandler::smallBranchAndBound: return "smallBranchAndBound";
    case CbcEventHandler::heuristicPass: return "heuristicPass";
    case CbcEventHandler::convertToCuts: return "convertToCuts";
    case CbcEventHandler::endSearch: return "endSearch";
    default: return "other";
    }
}

struct ExternalIncumbentMailbox {
    std::mutex mu;
    std::atomic<uint64_t> generation{0};
    std::vector<double> orig_solution;
    const CglPreProcess* cached_pre_ptr = nullptr;
    std::vector<int> cached_pre_orig_cols;
    uint64_t accepted_count = 0;

    // Capture cbcPreProcessPointer->originalColumns() BEFORE any postProcess()
    // call. CglPreProcess.hpp warns that calling originalColumns() after
    // postProcess() just returns 0, 1, 2, ...
    void ensure_preprocess_cols_cached() {
        if (!cbcPreProcessPointer)
            return;
        std::lock_guard<std::mutex> lock(mu);
        if (cached_pre_ptr == cbcPreProcessPointer)
            return;
        int num_solvers = cbcPreProcessPointer->numberSolvers();
        const OsiSolverInterface* preprocessed =
            (num_solvers > 0) ? cbcPreProcessPointer->modifiedModel(num_solvers - 1) : nullptr;
        if (!preprocessed)
            return;
        const int n = preprocessed->getNumCols();
        if (n < 0)
            return;
        if (n == 0) {
            cached_pre_orig_cols.clear();
            cached_pre_ptr = cbcPreProcessPointer;
            return;
        }
        const int* oc = cbcPreProcessPointer->originalColumns();
        if (!oc)
            return;
        cached_pre_orig_cols.assign(oc, oc + n);
        cached_pre_ptr = cbcPreProcessPointer;
        if (debug_events()) {
            std::cout << "collo_cbc[dbg] cached CglPreProcess originalColumns: ptr="
                      << (const void*)cached_pre_ptr
                      << " preprocessed_cols=" << n << std::endl;
        }
    }
};

// Return true when `m` is a nested heuristic mini branch-and-bound sub-MIP
// (Feasibility Pump mini-B&B, RINS, RENS, LocalTreeSearch, CombineSolutions,
// etc.).
//
// In CBC 2.10 (see `CbcModel.hpp` `specialOptions_`):
//   - Heuristic sub-MIP under top-level: bit 11 (2048: "Mark as in small
//     branch and bound") is SET and bit 26 (67108864) is CLEAR.
//   - Heuristic sub-MIP inside a restarted complete search: inherits bit 26
//     (67108864) AND has bit 11 (2048) SET.
//   - Restarted complete search ("Cbc0044I Reduced cost fixing ... restarting
//     search"): bit 11 (2048) is CLEAR and bit 26 (67108864: "child model but
//     going for complete search") is SET.
//
// Check ONLY `m` itself (not its parent): CBC temporarily sets bit 11 (2048)
// and bit 20 (1048576) on the parent while a restarted complete-search child
// runs.
static bool is_heuristic_submip(const CbcModel* m) {
    if (!m)
        return false;
    const int opts = m->specialOptions();
    if ((opts & 2048) != 0)
        return true;
    if (m->parentModel() != nullptr && (opts & 67108864) == 0)
        return true;
    return false;
}

class ColloMailboxHeuristic : public CbcHeuristic {
public:
    ColloMailboxHeuristic()
        : CbcHeuristic(),
          mailbox_(nullptr),
          orig_num_cols_(0),
          last_seen_gen_(0) {
        setWhen(3);
        setWhereFrom(31);
    }

    ColloMailboxHeuristic(
        CbcModel& model,
        ExternalIncumbentMailbox* mailbox,
        int32_t orig_num_cols
    )
        : CbcHeuristic(model),
          mailbox_(mailbox),
          orig_num_cols_(orig_num_cols),
          last_seen_gen_(0) {
        setWhen(3);
        setWhereFrom(31);
    }

    ColloMailboxHeuristic(const ColloMailboxHeuristic& rhs)
        : CbcHeuristic(rhs),
          mailbox_(rhs.mailbox_),
          orig_num_cols_(rhs.orig_num_cols_),
          last_seen_gen_(rhs.last_seen_gen_) {}

    ColloMailboxHeuristic& operator=(const ColloMailboxHeuristic& rhs) {
        if (this != &rhs) {
            CbcHeuristic::operator=(rhs);
            mailbox_ = rhs.mailbox_;
            orig_num_cols_ = rhs.orig_num_cols_;
            last_seen_gen_ = rhs.last_seen_gen_;
        }
        return *this;
    }

    ~ColloMailboxHeuristic() override {}

    CbcHeuristic* clone() const override {
        if (debug_events()) {
            std::cout << "collo_cbc[dbg] ColloMailboxHeuristic::clone from " << (const void*)this
                      << " model=" << (const void*)model_ << std::endl;
        }
        return new ColloMailboxHeuristic(*this);
    }

    void setModel(CbcModel* model) override {
        CbcHeuristic::setModel(model);
        last_seen_gen_ = 0;
        if (mailbox_)
            mailbox_->ensure_preprocess_cols_cached();
        if (debug_events()) {
            std::cout << "collo_cbc[dbg] ColloMailboxHeuristic::setModel " << (const void*)this
                      << " model=" << (const void*)model << std::endl;
        }
    }

    void resetModel(CbcModel* model) override {
        model_ = model;
        last_seen_gen_ = 0;
        if (mailbox_)
            mailbox_->ensure_preprocess_cols_cached();
        if (debug_events()) {
            std::cout << "collo_cbc[dbg] ColloMailboxHeuristic::resetModel " << (const void*)this
                      << " model=" << (const void*)model << std::endl;
        }
    }

    bool shouldHeurRun(int whereFrom) override {
        if (!mailbox_ || when_ == 0)
            return false;
        if (model_ && is_heuristic_submip(model_))
            return false;
        uint64_t g = mailbox_->generation.load(std::memory_order_acquire);
        bool run = (g != last_seen_gen_);
        if (debug_events() && run) {
            std::cout << "collo_cbc[dbg] ColloMailboxHeuristic::shouldHeurRun whereFrom="
                      << whereFrom << " gen=" << g << " last=" << last_seen_gen_
                      << " model=" << (const void*)model_ << std::endl;
        }
        return run;
    }

    int solution(double& objectiveValue, double* newSolution) override {
        if (!mailbox_ || when_ == 0)
            return 0;
        if (mailbox_->generation.load(std::memory_order_acquire) == last_seen_gen_)
            return 0;

        if (debug_events()) {
            std::cout << "collo_cbc[dbg] ColloMailboxHeuristic::solution enter model="
                      << (const void*)model_
                      << " specialOptions=" << (model_ ? model_->specialOptions() : -1)
                      << " cont=" << (model_ ? (const void*)model_->continuousSolver() : nullptr)
                      << " objVal=" << objectiveValue << std::endl;
        }

        // Guard BEFORE consuming `last_seen_gen_`: ignore nested heuristic
        // sub-MIPs (`is_heuristic_submip`) and early root calls before
        // `continuousSolver()` is ready.
        if (!model_ || !newSolution || is_heuristic_submip(model_) ||
            model_->continuousSolver() == nullptr) {
            return 0;
        }

        mailbox_->ensure_preprocess_cols_cached();

        uint64_t gen = 0;
        std::vector<double> orig_sol;
        const CglPreProcess* pre_ptr = nullptr;
        std::vector<int> pre_orig_cols;
        {
            std::lock_guard<std::mutex> lock(mailbox_->mu);
            gen = mailbox_->generation.load(std::memory_order_relaxed);
            if (gen == last_seen_gen_ ||
                static_cast<int32_t>(mailbox_->orig_solution.size()) != orig_num_cols_) {
                return 0;
            }
            orig_sol = mailbox_->orig_solution;
            pre_ptr = mailbox_->cached_pre_ptr;
            pre_orig_cols = mailbox_->cached_pre_orig_cols;
        }
        last_seen_gen_ = gen;

        const int model_num_cols = model_->getNumCols();
        if (model_num_cols <= 0)
            return 0;

        // Build mapping: model_ column index -> original column index (or -1
        // for synthetic columns such as preprocessing clique slacks).
        std::vector<int> col_map(model_num_cols);
        for (int c = 0; c < model_num_cols; c++)
            col_map[c] = c;

        if (cbcPreProcessPointer) {
            int num_solvers = cbcPreProcessPointer->numberSolvers();
            const OsiSolverInterface* preprocessed =
                (num_solvers > 0) ? cbcPreProcessPointer->modifiedModel(num_solvers - 1) : nullptr;
            if (!preprocessed || pre_ptr != cbcPreProcessPointer ||
                static_cast<int>(pre_orig_cols.size()) != preprocessed->getNumCols()) {
                return 0;
            }

            const CbcModel* m = model_;
            while (m->getNumCols() != preprocessed->getNumCols()) {
                const CbcModel* parent = m->parentModel();
                const int* oc = m->originalColumns();
                if (!parent || !oc)
                    return 0;
                const int parent_n = parent->getNumCols();
                for (int& mapped : col_map) {
                    if (mapped < 0 || mapped >= m->getNumCols())
                        return 0;
                    int pj = oc[mapped];
                    if (pj < 0 || pj >= parent_n)
                        return 0;
                    mapped = pj;
                }
                m = parent;
            }

            const int pre_n = static_cast<int>(pre_orig_cols.size());
            for (int& mapped : col_map) {
                if (mapped < 0 || mapped >= pre_n)
                    return 0;
                int orig_j = pre_orig_cols[mapped];
                if (orig_j >= 0 && orig_j < orig_num_cols_) {
                    mapped = orig_j;
                } else {
                    mapped = -1;
                }
            }
        } else {
            const CbcModel* m = model_;
            while (m->getNumCols() != orig_num_cols_) {
                const CbcModel* parent = m->parentModel();
                const int* oc = m->originalColumns();
                if (!parent || !oc)
                    return 0;
                const int parent_n = parent->getNumCols();
                for (int& mapped : col_map) {
                    if (mapped < 0 || mapped >= m->getNumCols())
                        return 0;
                    int pj = oc[mapped];
                    if (pj < 0 || pj >= parent_n)
                        return 0;
                    mapped = pj;
                }
                m = parent;
            }
        }

        // Clone continuousSolver() (global bounds, never node-local solver()).
        const OsiSolverInterface* cont = model_->continuousSolver();
        std::unique_ptr<OsiClpSolverInterface> clone(
            dynamic_cast<OsiClpSolverInterface*>(cont ? cont->clone() : nullptr));
        if (!clone)
            return 0;

        const int n = clone->getNumCols();
        if (n != model_num_cols)
            return 0;

        // Fix mapped integer columns only; leave continuous columns and
        // preprocessing slacks free so Clp computes an optimal feasible completion.
        for (int c = 0; c < n; c++) {
            int orig_j = col_map[c];
            if (orig_j < 0 || orig_j >= orig_num_cols_)
                continue;
            if (!clone->isInteger(c))
                continue;
            double raw = orig_sol[orig_j];
            if (!std::isfinite(raw))
                return 0;
            double val = std::floor(raw + 0.5);
            double lo = clone->getColLower()[c];
            double hi = clone->getColUpper()[c];
            if (val < lo - 1e-6 || val > hi + 1e-6)
                return 0;
            double clamped = val;
            if (clamped < lo)
                clamped = lo;
            if (clamped > hi)
                clamped = hi;
            clone->setColBounds(c, clamped, clamped);
        }

        ClpSimplex* lp = clone->getModelPtr();
        if (!lp)
            return 0;
        clone->messageHandler()->setLogLevel(0);
        lp->setLogLevel(0);
        lp->allSlackBasis();
        lp->initialSolve();
        if (!lp->isProvenOptimal())
            return 0;
        lp->computeObjectiveValue(false);

        const double* sol_ptr = clone->getColSolution();
        if (!sol_ptr)
            return 0;
        std::vector<double> cand(sol_ptr, sol_ptr + n);
        for (int i = 0; i < n; i++) {
            if (!std::isfinite(cand[i]))
                return 0;
            if (clone->isInteger(i)) {
                double rounded = std::floor(cand[i] + 0.5);
                if (std::fabs(cand[i] - rounded) > 1e-6)
                    return 0;
                cand[i] = rounded;
            }
        }

        double cand_obj = clone->getObjValue() * model_->getObjSense();
        double checked = model_->checkSolution(objectiveValue, cand.data(), 0, cand_obj);
        if (std::isfinite(checked) && checked < objectiveValue - 1e-7) {
            std::memcpy(newSolution, cand.data(), static_cast<size_t>(n) * sizeof(double));
            objectiveValue = checked;
            uint64_t total_accepted = 0;
            {
                std::lock_guard<std::mutex> lock(mailbox_->mu);
                mailbox_->accepted_count++;
                total_accepted = mailbox_->accepted_count;
            }
            if (debug_events()) {
                std::cout << "collo_cbc[dbg] ColloMailboxHeuristic accepted gen=" << gen
                          << " checked=" << checked
                          << " total_accepted=" << total_accepted
                          << " model=" << (const void*)model_
                          << std::endl;
            }
            return 1;
        }

        if (debug_events()) {
            std::cout << "collo_cbc[dbg] ColloMailboxHeuristic rejected gen=" << gen
                      << " cand_obj=" << cand_obj
                      << " checked=" << checked
                      << " cutoff=" << objectiveValue
                      << " model=" << (const void*)model_
                      << std::endl;
        }
        return 0;
    }

private:
    ExternalIncumbentMailbox* mailbox_;
    int32_t orig_num_cols_;
    uint64_t last_seen_gen_;
};

class ColloEventHandler : public CbcEventHandler {
public:
    ColloCbcCallback callback_;
    void* user_data_;
    // The originally-loaded solver (original column space) — used to compute the
    // objective of a reconstructed incumbent in an offset-safe way.
    const OsiSolverInterface* orig_solver_;
    int32_t orig_num_cols_;
    // Solution ids already reported, so each incumbent is reconstructed once.
    std::set<int> seen_solutions_;
    // Holds the original-space incumbent so the pointer handed to Rust stays
    // valid for the duration of the callback (Rust copies it immediately).
    std::vector<double> original_solution_;
    // Points at a flag owned by collo_cbc_solve, raised whenever this handler
    // returns `stop`. CBC clones the handler when it hands it to the model it
    // actually searches, and the clone copies the pointer, so whichever
    // instance asks to stop raises the one flag collo_cbc_solve reads back.
    bool* stop_requested_;
    // Points at a slot owned by collo_cbc_solve holding the model CBC is
    // actually searching, identified by the `treeStatus` events it fires ("a
    // tree status interval has arrived").
    //
    // After preprocessing, CbcMain1 searches a model whose parentModel() is the
    // top-level one, and it may abandon that model and restart on a smaller one
    // (reduced cost fixing) — so the parent pointer cannot identify the searcher
    // and neither can nesting depth, because a heuristic sub-MIP sits at the
    // same depth. Only treeStatus separates them: measured on the real case, the
    // restarted searcher fired 12 and neither sub-MIP fired one.
    //
    // The slot is shared rather than a plain member for the same reason as
    // stop_requested_: CBC clones the handler per model, so a per-instance latch
    // would leave the top-level handler never learning about the searcher.
    // Until the first treeStatus, the top-level model is authoritative — that is
    // where the root incumbent comes from.
    const CbcModel** search_model_;
    ExternalIncumbentMailbox* mailbox_;

    ColloEventHandler()
        : CbcEventHandler(), callback_(nullptr), user_data_(nullptr),
          orig_solver_(nullptr), orig_num_cols_(0), stop_requested_(nullptr),
          search_model_(nullptr), mailbox_(nullptr) {}

    ColloEventHandler(CbcModel* model, ColloCbcCallback cb, void* ud,
                      const OsiSolverInterface* orig_solver, int32_t orig_num_cols,
                      bool* stop_requested, const CbcModel** search_model,
                      ExternalIncumbentMailbox* mailbox)
        : CbcEventHandler(model), callback_(cb), user_data_(ud),
          orig_solver_(orig_solver), orig_num_cols_(orig_num_cols),
          stop_requested_(stop_requested), search_model_(search_model),
          mailbox_(mailbox) {}

    ColloEventHandler(const ColloEventHandler& rhs)
        : CbcEventHandler(rhs), callback_(rhs.callback_), user_data_(rhs.user_data_),
          orig_solver_(rhs.orig_solver_), orig_num_cols_(rhs.orig_num_cols_),
          seen_solutions_(rhs.seen_solutions_), stop_requested_(rhs.stop_requested_),
          search_model_(rhs.search_model_), mailbox_(rhs.mailbox_) {}

    ColloEventHandler& operator=(const ColloEventHandler& rhs) {
        if (this != &rhs) {
            CbcEventHandler::operator=(rhs);
            callback_ = rhs.callback_;
            user_data_ = rhs.user_data_;
            orig_solver_ = rhs.orig_solver_;
            orig_num_cols_ = rhs.orig_num_cols_;
            seen_solutions_ = rhs.seen_solutions_;
            stop_requested_ = rhs.stop_requested_;
            search_model_ = rhs.search_model_;
            mailbox_ = rhs.mailbox_;
        }
        return *this;
    }

    ~ColloEventHandler() override {}

    CbcEventHandler* clone() const override {
        // CBC clones the handler when it hands it to the model it actually runs
        // branch and bound on, so this says whether the handler followed.
        if (debug_events()) {
            std::cout << "collo_cbc[dbg] clone handler from " << (const void*)this
                      << " (model=" << (const void*)getModel() << ")" << std::endl;
        }
        return new ColloEventHandler(*this);
    }

    CbcAction event(CbcEvent whichEvent) override {
        // Cache CglPreProcess::originalColumns() before any postProcess() call
        // (and before any authoritative filtering).
        if (mailbox_)
            mailbox_->ensure_preprocess_cols_cached();

        // Trace every event as it arrives, so what CBC fires stays
        // distinguishable from what we pass on (the "reported" line below).
        // `model` is printed as a pointer: CbcMain1 runs branch and bound on a
        // model it builds itself after preprocessing, and may restart on yet
        // another one, so a changing pointer says which model the events are
        // coming from.
        if (debug_events()) {
            const CbcModel* dm = getModel();
            std::cout << "collo_cbc[dbg] event=" << event_name(whichEvent)
                      << "(" << (int)whichEvent << ")"
                      << " callback=" << (callback_ ? "set" : "null")
                      << " model=" << (const void*)dm
                      << " parent=" << (dm ? (const void*)dm->parentModel() : nullptr)
                      << " specialOptions=" << (dm ? dm->specialOptions() : -1)
                      << " nodes=" << (dm ? dm->getNodeCount() : -1)
                      << " solutions=" << (dm ? dm->getSolutionCount() : -1)
                      << " best_possible=" << (dm ? dm->getBestPossibleObjValue() : 0.0)
                      << std::endl;
        }

        if (!callback_)
            return noAction;

        const CbcModel* m = getModel();
        if (!m)
            return noAction;

        // Heuristic mini branch-and-bound sub-MIPs can run long enough to fire
        // `treeStatus`. Never let a sub-MIP hijack `search_model_`: its local
        // dual bound is valid only under its artificially fixed columns (and
        // can exceed global feasible objectives), and latching its stack/heap
        // address would silence the real top-level search model once the
        // sub-MIP returns.
        const bool submip = is_heuristic_submip(m);
        if (!submip && whichEvent == treeStatus && search_model_)
            *search_model_ = m;

        // The searching model speaks for the solve; anything else is a nested
        // heuristic sub-MIP working in its own reduced column space, where the
        // bound and the incumbent mean nothing to us.
        const CbcModel* searcher = search_model_ ? *search_model_ : nullptr;
        const bool authoritative =
            !submip && (searcher ? (m == searcher) : (m->parentModel() == nullptr));

        // If a restarted complete-search child finishes, release `search_model_`
        // back to its parent so any subsequent top-level events are not silenced.
        if (authoritative && whichEvent == endSearch && search_model_ &&
            *search_model_ == m && m->parentModel() != nullptr) {
            *search_model_ = m->parentModel();
        }

        ColloCbcProgress progress;

        if (!authoritative) {
            // Report a bare tick: nothing here is transmissible, but the
            // callback still has to run so the deadlines are checked and a stop
            // request still relays while the sub-MIP holds the solve.
            progress.event_type = COLLO_CBC_EVENT_TICK;
            progress.incumbent_status = COLLO_CBC_INCUMBENT_NONE;
            progress.best_obj = 0.0;
            progress.best_bound = 0.0;
            progress.node_count = 0;
            progress.solutions_found = 0;
            progress.solution = nullptr;
            progress.num_cols = 0;
            int result = callback_(&progress, user_data_);
            if (debug_events()) {
                std::cout << "collo_cbc[dbg]   reported tick -> "
                          << (result != 0 ? "stop" : "continue") << std::endl;
            }
            return relay(result);
        }

        bool is_solution = (whichEvent == solution || whichEvent == heuristicSolution);
        progress.event_type = is_solution
            ? COLLO_CBC_EVENT_SOLUTION
            : COLLO_CBC_EVENT_TREE_STATUS;
        progress.incumbent_status = COLLO_CBC_INCUMBENT_NONE;
        // best_obj is only meaningful with a reconstructed incumbent (set on the
        // OK path below). We never report m->getObjValue(): it is in CBC's
        // preprocessed column space and carries a preprocessing offset. The whole
        // Rust side lives in original space, so an objective only exists as a
        // property of a successfully reconstructed, original-space incumbent.
        progress.best_obj = 0.0;
        // getBestPossibleObjValue() is reported in the sense of `m`, CBC's
        // *preprocessed* model. CBC tends to negate the objective and minimize a
        // maximization problem, so `m`'s sense can differ from the user's — but
        // this isn't guaranteed, so we don't blanket-flip. Instead we correct
        // only when the two senses actually differ: the product of the original
        // solver's sense and `m`'s sense is +1 when they agree (bound already in
        // user space) and -1 when they don't (bound negated, flip it back).
        double orig_sense = orig_solver_ ? orig_solver_->getObjSense() : 1.0;
        double sense_correction = orig_sense * m->getObjSense();
        progress.best_bound = sense_correction * m->getBestPossibleObjValue();
        progress.node_count = m->getNodeCount();
        progress.solutions_found = m->getSolutionCount();
        progress.solution = nullptr;
        progress.num_cols = 0;

        // Reconstruct the incumbent (preprocessed -> original column space) once
        // per distinct solution. m->bestSolution() is in CBC's preprocessed space.
        //
        // Reconstruct *first* and only commit the solution id to seen_solutions_
        // on success: a transient reconstruction failure must not permanently
        // drop the incumbent (getSolutionCount() is monotonic, so the id would
        // never recur). On failure we report COLLO_CBC_INCUMBENT_FAILED and let
        // the consumer decide.
        if (is_solution) {
            int solution_id = m->getSolutionCount();
            if (seen_solutions_.find(solution_id) == seen_solutions_.end()) {
                if (orig_solver_ &&
                    reconstruct_incumbent(m, orig_num_cols_, original_solution_)) {
                    seen_solutions_.insert(solution_id);
                    progress.incumbent_status = COLLO_CBC_INCUMBENT_OK;
                    progress.solution = original_solution_.data();
                    progress.num_cols = orig_num_cols_;
                    // Objective from the original problem, offset-safe and
                    // consistent with the final solution's objective.
                    progress.best_obj =
                        original_objective(orig_solver_, original_solution_);
                } else {
                    progress.incumbent_status = COLLO_CBC_INCUMBENT_FAILED;
                }
            }
        }

        int result = callback_(&progress, user_data_);
        if (debug_events()) {
            std::cout << "collo_cbc[dbg]   reported incumbent="
                      << (progress.incumbent_status == COLLO_CBC_INCUMBENT_OK ? "ok"
                          : progress.incumbent_status == COLLO_CBC_INCUMBENT_FAILED
                              ? "failed"
                              : "none")
                      << " best_obj=" << progress.best_obj
                      << " best_bound=" << progress.best_bound
                      << " -> " << (result != 0 ? "stop" : "continue")
                      << std::endl;
        }
        return relay(result);
    }

private:
    // Turn the callback's answer into a CBC action, recording that the stop came
    // from us — see the status mapping in collo_cbc_solve for why we track that
    // rather than read CBC's status code.
    CbcAction relay(int result) {
        if (result == 0)
            return noAction;
        if (stop_requested_)
            *stop_requested_ = true;
        return stop;
    }
};

struct ColloCbcModel {
    OsiClpSolverInterface* solver;
    int32_t num_cols;
    int32_t num_rows;

    std::vector<std::string> cmdargs;

    std::vector<double> mip_start;
    bool has_mip_start;

    ColloCbcStatus status;
    double obj_value;
    double best_bound;
    int32_t node_count;
    std::vector<double> solution;
    bool has_solution;
    int32_t log_level;

    std::mutex mailbox_mu;
    ExternalIncumbentMailbox* active_mailbox;
};

struct ActiveMailboxGuard {
    ColloCbcModel* model;

    ActiveMailboxGuard(ColloCbcModel* m, ExternalIncumbentMailbox* mb) : model(m) {
        std::lock_guard<std::mutex> lock(model->mailbox_mu);
        model->active_mailbox = mb;
    }

    ~ActiveMailboxGuard() {
        std::lock_guard<std::mutex> lock(model->mailbox_mu);
        model->active_mailbox = nullptr;
    }

    ActiveMailboxGuard(const ActiveMailboxGuard&) = delete;
    ActiveMailboxGuard& operator=(const ActiveMailboxGuard&) = delete;
};

extern "C" {

void collo_cbc_unbuffer_output(void) {
    // Both paths CBC's log can take. CoinMessageHandler prints through C stdout,
    // and this file's own debug output goes through std::cout, which shares that
    // buffer only while iostreams are synced with stdio. `unitbuf` covers it
    // whatever the sync state.
    setvbuf(stdout, NULL, _IONBF, 0);
    setvbuf(stderr, NULL, _IONBF, 0);
    std::cout << std::unitbuf;
    std::cerr << std::unitbuf;
}

ColloCbcModel* collo_cbc_new(void) {
    auto* model = new ColloCbcModel();
    model->solver = new OsiClpSolverInterface();
    model->num_cols = 0;
    model->num_rows = 0;
    model->has_mip_start = false;
    model->status = COLLO_CBC_ERROR;
    model->obj_value = INFINITY;
    model->best_bound = -INFINITY;
    model->node_count = 0;
    model->has_solution = false;
    model->log_level = -1;
    model->active_mailbox = nullptr;
    return model;
}

void collo_cbc_free(ColloCbcModel* model) {
    if (!model)
        return;
    delete model->solver;
    delete model;
}

void collo_cbc_load_problem(
    ColloCbcModel* model,
    int32_t num_cols, int32_t num_rows, int32_t obj_sense,
    const double* col_lb, const double* col_ub,
    const double* obj_coeffs, const int32_t* is_integer,
    const int32_t* mat_start, const int32_t* mat_index,
    const double* mat_value, int32_t nnz,
    const double* row_lb, const double* row_ub
) {
    model->num_cols = num_cols;
    model->num_rows = num_rows;

    CoinPackedMatrix matrix(true, num_rows, num_cols,
        nnz, mat_value, mat_index, mat_start, nullptr);

    model->solver->loadProblem(
        matrix, col_lb, col_ub, obj_coeffs, row_lb, row_ub);

    model->solver->setObjSense(obj_sense);

    for (int32_t i = 0; i < num_cols; i++) {
        if (is_integer[i])
            model->solver->setInteger(i);
    }
}

void collo_cbc_set_parameter(ColloCbcModel* m, const char* key, const char* value) {
    std::string argname = std::string("-") + key;
    for (size_t i = 0; i + 1 < m->cmdargs.size(); i++) {
        if (m->cmdargs[i] == argname) {
            m->cmdargs[i + 1] = std::string(value);
            return;
        }
    }
    m->cmdargs.push_back(argname);
    m->cmdargs.push_back(std::string(value));
}

void collo_cbc_set_log_level(ColloCbcModel* m, int32_t level) {
    m->log_level = level;
    m->solver->messageHandler()->setLogLevel(level);
}

void collo_cbc_set_mip_start(ColloCbcModel* m, const double* values, int32_t num_cols) {
    m->mip_start.assign(values, values + num_cols);
    m->has_mip_start = true;
}

int collo_cbc_inject_incumbent(ColloCbcModel* m, const double* values, int32_t num_cols) {
    if (!m || (!values && num_cols > 0) || num_cols != m->num_cols || num_cols < 0)
        return -1;
    // Strict lock order: m->mailbox_mu -> mb->mu.
    std::lock_guard<std::mutex> m_lock(m->mailbox_mu);
    ExternalIncumbentMailbox* mb = m->active_mailbox;
    if (!mb)
        return -1;
    uint64_t new_gen = 0;
    {
        std::lock_guard<std::mutex> mb_lock(mb->mu);
        if (num_cols > 0) {
            mb->orig_solution.assign(values, values + num_cols);
        } else {
            mb->orig_solution.clear();
        }
        new_gen = mb->generation.load(std::memory_order_relaxed) + 1;
        mb->generation.store(new_gen, std::memory_order_release);
    }
    if (debug_events()) {
        std::cout << "collo_cbc[dbg] injected incumbent into mailbox: gen=" << new_gen
                  << " num_cols=" << num_cols << std::endl;
    }
    return 0;
}

ColloCbcStatus collo_cbc_solve(ColloCbcModel* m, ColloCbcCallback cb, void* user_data) {
    m->has_solution = false;
    m->obj_value = INFINITY;
    m->best_bound = -INFINITY;
    m->node_count = 0;
    m->solution.clear();

    // Pure LP path: no integer variables
    bool has_integers = false;
    for (int32_t i = 0; i < m->num_cols; i++) {
        if (m->solver->isInteger(i)) {
            has_integers = true;
            break;
        }
    }

    if (!has_integers) {
        if (m->solver->basisIsAvailable()) {
            m->solver->resolve();
        } else {
            m->solver->initialSolve();
        }

        if (m->solver->isProvenPrimalInfeasible()) {
            m->status = COLLO_CBC_INFEASIBLE;
            return m->status;
        }

        m->obj_value = m->solver->getObjValue();
        m->best_bound = m->obj_value;
        if (m->num_cols > 0) {
            m->solution.assign(
                m->solver->getColSolution(),
                m->solver->getColSolution() + m->num_cols);
        }
        m->has_solution = true;
        m->status = COLLO_CBC_OPTIMAL;
        return m->status;
    }

    // MIP path: use CbcMain0/CbcMain1 for full solver setup
    // (cut generators, heuristics, preprocessing, etc.). We let CBC do its own
    // default preprocessing; the event handler reconstructs original-space
    // incumbents via CBC's published CglPreProcess (cbcPreProcessPointer). The
    // final solution returned by CbcMain1 is already in original space (CbcMain1
    // postprocesses before returning).
    //
    // Declare `mailbox` BEFORE `cbcModel` so `cbcModel` (and its cloned event
    // handlers and heuristics holding `ExternalIncumbentMailbox*`) is destroyed
    // first.
    ExternalIncumbentMailbox mailbox;
    CbcModel cbcModel(*m->solver);

    CbcSolverUsefulData cbcData;
    CbcMain0(cbcModel, cbcData);

    if (m->log_level >= 0) {
        cbcModel.setLogLevel(m->log_level);
    }

    // Install event handler (after CbcMain0, before CbcMain1). The handler
    // raises `stop_requested` when the callback asks to stop; see the status
    // mapping after CbcMain1 for why we track that ourselves. `search_model`
    // holds whichever model CBC ends up searching. Both live here, not in the
    // handler, because CBC clones the handler per model and every clone has to
    // see the same two.
    bool stop_requested = false;
    const CbcModel* search_model = nullptr;
    ColloEventHandler handler(&cbcModel, cb, user_data, m->solver, m->num_cols,
                              &stop_requested, &search_model, &mailbox);
    cbcModel.passInEventHandler(&handler);

    ColloMailboxHeuristic mailbox_heur(cbcModel, &mailbox, m->num_cols);
    cbcModel.addHeuristic(&mailbox_heur, "ColloMailbox", 0);

    if (debug_events()) {
        std::cout << "collo_cbc[dbg] solve start: model=" << (const void*)&cbcModel
                  << " handler=" << (const void*)&handler
                  << " cols=" << m->num_cols << " rows=" << m->num_rows
                  << " sense=" << m->solver->getObjSense()
                  << " callback=" << (cb ? "set" : "null")
                  << " mip_start=" << (m->has_mip_start ? "yes" : "no")
                  << std::endl;
    }

    // Set MIPStart (before CbcMain1 so it's available during solve), in original
    // column space — CBC preprocesses it internally.
    if (m->has_mip_start && (int32_t)m->mip_start.size() == m->num_cols) {
        const double* objvec = m->solver->getObjCoefficients();
        double objval = 0;
        for (int i = 0; i < m->num_cols; i++) {
            objval += objvec[i] * m->mip_start[i];
        }
        cbcModel.setBestSolution(
            m->mip_start.data(), m->num_cols, objval, true);
    }

    // Build command-line args for CbcMain1
    std::vector<const char*> argv;
    argv.push_back("collo_cbc");
    for (size_t i = 0; i < m->cmdargs.size(); i++) {
        argv.push_back(m->cmdargs[i].c_str());
    }
    argv.push_back("-solve");
    argv.push_back("-quit");

    {
        ActiveMailboxGuard mailbox_guard(m, &mailbox);
        CbcMain1((int)argv.size(), argv.data(), cbcModel, NULL, cbcData);
    }

    // Extract results. CbcMain1 postprocesses, so bestSolution() is already in
    // original column space.
    m->node_count = cbcModel.getNodeCount();
    // Unlike the mid-solve event handler (which sees CBC's preprocessed model in
    // internal minimization sense), CbcMain1 has postprocessed by the time it
    // returns, so cbcModel reports the bound in the user's sense already.
    m->best_bound = cbcModel.getBestPossibleObjValue();

    if (cbcModel.bestSolution()) {
        m->obj_value = cbcModel.getObjValue();
        m->solution.assign(
            cbcModel.bestSolution(),
            cbcModel.bestSolution() + m->num_cols);
        m->has_solution = true;

        m->mip_start = m->solution;
        m->has_mip_start = true;
    }

    // Map status.
    //
    // A search we stopped ourselves is a stop, not an error. CBC has no named
    // constant for "stopped on user event" — CbcModel::status() documents it
    // only as the magic value 5 — so rather than trust a number that could
    // change under us, we go by the flag the event handler raised. `stopped`
    // is also what the Rust side means by stopped_by_callback, so this is the
    // property we actually want to report, not a proxy for it.
    //
    // A finished proof still wins: if CBC completed the search despite a late
    // stop request, "proven optimal" or "proven infeasible" is the better
    // answer, so cbc_status == 0 keeps precedence.
    int cbc_status = cbcModel.status();
    if (cbc_status == 0) {
        if (cbcModel.isProvenOptimal()) {
            m->status = COLLO_CBC_OPTIMAL;
        } else if (cbcModel.isProvenInfeasible()) {
            m->status = COLLO_CBC_INFEASIBLE;
        } else {
            m->status = COLLO_CBC_ERROR;
        }
    } else if (stop_requested) {
        m->status = COLLO_CBC_STOPPED;
    } else if (cbc_status == 1) {
        m->status = COLLO_CBC_STOPPED;
    } else {
        m->status = COLLO_CBC_ERROR;
    }

    return m->status;
}

double collo_cbc_get_obj_value(const ColloCbcModel* m) {
    return m->obj_value;
}

double collo_cbc_get_best_bound(const ColloCbcModel* m) {
    return m->best_bound;
}

int32_t collo_cbc_get_node_count(const ColloCbcModel* m) {
    return m->node_count;
}

int32_t collo_cbc_get_solution(const ColloCbcModel* m, double* out, int32_t num_cols) {
    if (!m->has_solution)
        return -1;
    int32_t n = (num_cols < m->num_cols) ? num_cols : m->num_cols;
    for (int32_t i = 0; i < n; i++)
        out[i] = m->solution[i];
    return 0;
}

int32_t collo_cbc_get_num_cols(const ColloCbcModel* m) {
    return m->num_cols;
}

} // extern "C"
