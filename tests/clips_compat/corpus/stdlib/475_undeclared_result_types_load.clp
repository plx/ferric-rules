; A nested call loads if its declared result overlaps the argument's types, or
; if CLIPS does not know its type. Only the calls in the THEN branch run.
(deffunction number () 3)
(defglobal ?*g* = 4)
(defrule r =>
  (if TRUE then
      (printout t (+ 1 (number)) (+ 1 ?*g*) (+ 1 (nth$ 1 (create$ 1))) (+ 1 (if TRUE then 1))
        (evenp (+ 1 2)) (evenp (div 4 2)) (length$ (str-cat ab))
        (explode$ (upcase "abc")) (+ (expand$ (create$ 1 2))) crlf)
    else
      (+ 1 (progn (str-cat a)))
      (+ 1 (member$ a (create$ b)))
      (+ (str-cat 1) (expand$ (create$ 1 2)))
      (+ 1 (str-cat (expand$ (create$ 1 2))))
      (implode$ (nth$ 1 (create$ a)))
      (str-cat (printout t never))
      (str-cat (create$ a b))
      (retract (+ 1 2))
      (focus (sym-cat NO WHERE)))
  (loop-for-count (?i 1 (+ 1 2)) do (printout t ?i))
  (loop-for-count (number) do (printout t .))
  (progn$ (?x (first$ (create$ a b))) (printout t ?x))
  (printout t crlf))
