; A call with an `expand$` that has nothing to expand goes on after an error in a
; condition as if there had been none, unless it needs the argument.
(defrule positive (item ?x&:(> ?x 0)) =>)
(deffunction item (?x) (assert (item ?x)))
(deffunction fields ($?x) (assert (fields ?x)))
(deffunction skips (?x) (and FALSE (expand$ (item ?x))) (assert (skipped ?x)) done)
(defrule skipped (go skipped) => (assert (found (and FALSE (expand$ (item a1))))) (assert (after skipped)))
(defrule before (go before) => (assert (found (create$ (item a2) (or TRUE (expand$ (item 2)))))) (assert (after before)))
(defrule function (go function) => (assert (found (skips a3))) (assert (after function)))
(defrule list (go list) => (foreach ?i (create$ 1 (assert (item a4))) (if (and FALSE (expand$ (item 4))) then 1 else 2) (assert (list 1)) (assert (list 2))) (assert (after list)))
(defrule loop (go loop) => (progn$ (?i (create$ 1 (assert (item a5)))) (while (or TRUE (expand$ (item 5))) do (assert (loop)) (break))) (assert (after loop)))
(defrule needed (go needed) => (printout t (create$ 1 (expand$ (item a6))) crlf) (assert (never)))
(defrule expanded (go expanded) => (assert (found (create$ (expand$ (create$ 1 (assert (item a7))))))) (assert (never)))
(defrule called (go called) => (assert (found (fields (expand$ (create$ 1 (assert (item a8))))))) (assert (never)))
