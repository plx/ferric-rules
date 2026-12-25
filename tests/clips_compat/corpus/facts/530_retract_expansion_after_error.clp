; After a target that has failed, `expand$` has nothing to expand in the later ones.
; The call around it fails if it needs the argument. If not, the rest of the `retract`
; and the rule go on as if there had been no error.
(deffacts facts (a) (b) (c))
(defrule positive (item ?x&:(> ?x 0)) =>)
(deffunction say ($?x) (printout t "say " ?x crlf) 2)
(deffunction bad (?x) (+ ?x 1))
(defrule needed (go needed) => (retract none (nth$ 1 (create$ (expand$ (create$ 1 2)))) 3) (assert (never)))
(defrule failed (go failed) => (retract (bad x) (nth$ 1 (create$ (expand$ (create$ 1 2)))) 3) (assert (never)))
(defrule skipped (go skipped) => (retract none (if (and FALSE (expand$ (create$ 1 2))) then 1 else 3) (say 3)) (assert (after skipped)))
(defrule again (go again) => (retract none (if (and FALSE (expand$ (create$ 1 2))) then 1 else 2) (loop-for-count (?i 1 2) (say ?i)) (say 3) (progn 3)) (assert (never)))
(defrule condition (go condition) => (retract (nth$ 1 (create$ 1 (assert (item x)))) (nth$ 1 (create$ (expand$ (create$ 2 3)))) 3) (assert (never)))
(defrule function (go function) => (retract none (if (and FALSE (expand$ (say))) then 1 else 2) 3) (assert (after function)))
