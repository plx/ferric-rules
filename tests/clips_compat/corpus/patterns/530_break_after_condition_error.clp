; A `break` after the condition of its `if` has led to an error in a condition ends
; no more than the error does: neither the rest of the actions nor another rule
; follows before the next run. Without the `break`, a `while` still evaluates its
; condition once more.
(deftemplate one)
(deffacts d (one))
(defrule positive (item ?x&:(> ?x 0)) =>)
(defrule while (go while) => (while TRUE do (if (assert (item a)) then (break))) (assert (never)))
(defrule count (go count) => (loop-for-count 3 do (if (assert (item b)) then (break))) (assert (never)))
(defrule progn$ (go progn$) => (progn$ (?i (create$ 1 2)) (if (assert (item c)) then (break))) (assert (never)))
(defrule foreach (go foreach) => (foreach ?i (create$ 1 2) (if (not (assert (item d))) then 0 else (break))) (assert (never)))
(defrule do-for-fact (go do-for-fact) => (do-for-fact ((?q one)) TRUE (if (assert (item e)) then (break))) (assert (never)))
(defrule do-for-all (go do-for-all) => (do-for-all-facts ((?q one)) TRUE (if (assert (item f)) then (break))) (assert (never)))
(defrule delayed (go delayed) => (delayed-do-for-all-facts ((?q one)) TRUE (if (assert (item g)) then (break))) (assert (never)))
(defrule list (go list) => (progn$ (?i (create$ (assert (item h)) 2)) (break)) (assert (never)))
(defrule nested (go nested) => (while TRUE do (loop-for-count 2 do (if (assert (item i)) then (if TRUE then (break)))) (assert (never))) (assert (never)))
(defrule switch (go switch) => (while TRUE do (switch 1 (case 1 then (if (assert (item j)) then (break)))) (assert (never))) (assert (never)))
(defrule last (go last) => (while TRUE do (if (assert (item k)) then (break))))
(defrule again (go again) => (bind ?n 0) (while (assert (step (bind ?n (+ ?n 1)))) do (while (assert (inner ?n)) do (assert (item m)))) (assert (never)))
(defrule once (go once) => (bind ?n 0) (while (assert (once (bind ?n (+ ?n 1)))) do (if (assert (item n)) then (break))) (assert (never)))
(defrule cases (go cases) => (switch (assert (item l)) (case (assert (first)) then (assert (never))) (case (assert (second)) then (assert (never))) (default (assert (never)))) (assert (never)))
(defrule next (declare (salience -1)) (go ?x) => (printout t "next " ?x crlf))
